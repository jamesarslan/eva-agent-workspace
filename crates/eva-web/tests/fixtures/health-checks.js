// A broken settings file: the banner leads to Health checks, Fix repairs one row, and the page
// shows the new result. Every request to the doctor is answered here.
(async () => {
  const issues = [], repairs = [];
  const $ = selector => document.querySelector(selector);
  // Settings is drawn again after a repair, so the panel is looked up each time.
  const panelText = () => $("#settings-diagnostics-panel")?.innerText || "";
  const check = (ok, issue) => { if (!ok) issues.push(issue); };
  const wait = async (probe, label, tries = 250) => {
    for (let i = 0; i < tries; i++) {
      if (probe()) return;
      await new Promise(resolve => setTimeout(resolve, 20));
    }
    throw new Error("Missing " + label);
  };
  let broken = true, waiting = false, reads = 0;
  const git = { id: "git", title: "Git", status: "ok", detail: "ready", fix: "" };
  const model = { id: "model-demo", title: "Demo model", status: "warn", detail: "Not answering.", fix: "Run: ollama serve" };
  const agents = { id: "agents", title: "Agent programs", status: "warn", detail: "None installed.",
    fix: "Eva works without one. To add one, open First steps." };
  const browser = { id: "small-browser", title: "Small browser for agents", status: "skip", detail: "Not there yet.", fix: "Get it, 101 MB, once." };
  const settings = () => waiting
    ? { id: "settings-file", title: "Settings file", status: "warn", detail: "Eva still runs with other settings.",
      fix: "Run `eva service restart`, or stop Eva and start her again if you started her by hand." }
    : broken
    ? { id: "settings-file", title: "Settings file", status: "fail", detail: "Line 2 is broken.",
      fix: "Run `eva doctor settings-file --fix`", repair: "Put the last settings that worked back." }
    : { id: "settings-file", title: "Settings file", status: "ok", detail: "ready", fix: "" };
  const original = window.fetch;
  window.fetch = async (url, opts = {}) => {
    const path = new URL(url, location.href).pathname;
    if (path === "/api/health") {
      const health = await (await original.call(window, url, opts)).json();
      health.features.push("doctor_repair");
      health.settings = broken
        ? { state: "last-good", message: "Eva started with the last settings that worked." } : { state: "ok" };
      return Response.json(health);
    }
    if (path === "/api/local/doctor") {
      reads++;
      return Response.json({ checked_at: "2026-12-03T16:40:01Z", rows: [git, browser, model, agents, settings()] });
    }
    if (path === "/api/local/doctor/repair") {
      repairs.push(JSON.parse(opts.body));
      broken = false;
      return Response.json({ id: "settings-file", title: "Settings file", outcome: "repaired",
        reason: "The check is fine now.", changes: [], kept: ["/home/user/eva.toml.broken-1"], after: settings() });
    }
    return original.call(window, url, opts);
  };
  try {
    location.hash = "#/settings";
    await wait(() => $("#settings-diagnostics-panel"), "Health checks panel");
    check(reads === 0, "the checks ran before anyone looked at them");
    await wait(() => !$("#settings-file-banner").hidden, "banner from the next look at /api/health", 1000);
    check($("#settings-file-banner").innerText.includes("last settings that worked"), "banner text");
    location.hash = "#/usage";
    await wait(() => !$("#settings-diagnostics-panel"), "another page");
    $("#settings-file-banner-link").click();
    await wait(() => $("[data-doctor-fix='settings-file']"), "Fix button");
    const panel = $("#settings-diagnostics-panel");
    check(!panel.classList.contains("is-cat-hidden") && $("#settings-cat-maintenance").getAttribute("aria-current") === "page", "panel not open");
    const titles = [...panel.querySelectorAll(".row-title")].map(n => n.textContent);
    check(titles.join() === "Settings file,Demo model,Agent programs,Small browser for agents,Git", "problems come first: " + titles);
    check(panel.querySelectorAll("[data-doctor-fix]").length === 1, "a Fix button where Eva has no repair");
    check(panel.innerText.includes("Put the last settings that worked back."), "what the repair does");
    check(panel.querySelector(".cmd-code")?.textContent === "ollama serve", "the next step of the model");
    check(![...panel.querySelectorAll(".cmd-code")].some(n => n.textContent.includes("works without")), "a sentence is offered as a command");
    check(!panel.querySelector(".diagnostics-rest").open, "good checks should be folded");
    check(![...panel.querySelectorAll(".diagnostics-rest .row-title")].some(n => n.textContent.startsWith("Small browser")), "the small browser is folded away");
    check(document.documentElement.scrollWidth <= innerWidth + 1, "page is too wide");
    $("[data-doctor-fix='settings-file']").click();
    await wait(() => panelText().includes("Settings file: repaired"), "result");
    await wait(() => $("#settings-diagnostics-panel") && !$("[data-doctor-fix]"), "new check");
    check(panelText().includes("/home/user/eva.toml.broken-1"), "the kept file");
    check(JSON.stringify(repairs) === '[{"id":"settings-file","shown":"Put the last settings that worked back."}]',
      "repair request " + JSON.stringify(repairs));
    await wait(() => $("#settings-file-banner").hidden, "banner gone");
    // The file is fine again, but Eva still runs with other settings.
    waiting = true;
    $("#diagnostics-check").click();
    const commands = () => [...document.querySelectorAll("#settings-diagnostics-panel .cmd-code")].map(n => n.textContent);
    await wait(() => commands().includes("eva service restart"), "restart command");
    check(!$("[data-doctor-fix]"), "a Fix button for a restart");
  } catch (err) {
    issues.push(String(err && err.message || err));
  }
  return issues;
})();
