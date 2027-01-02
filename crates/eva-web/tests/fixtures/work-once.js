// Real isolated preview. A synthetic turn never runs a command or sees an account.
(async () => {
  const $ = sel => document.querySelector(sel);
  const check = (v, why) => { if (!v) throw new Error(why); };
  const wait = async (probe, why) => {
    const end = performance.now() + 5000;
    while (!probe()) {
      if (performance.now() > end) throw new Error(why);
      await new Promise(resolve => requestAnimationFrame(resolve));
    }
  };
  const original = window.fetch;
  const url = "/api/local/work-sessions";
  const saved = async () => (await (await original(url)).json()).projects.find(p => p.id === "p_notes").last_profile;
  const writes = [];
  let older = false, missingLevel = false, stale = false;
  let outage = false;
  let accessChecks = 0;
  window.fetch = async (input, opts = {}) => {
    const target = new URL(input, location.href);
    if (target.origin !== location.origin) throw new Error("external request");
    if (target.pathname === "/api/local/presets" && new Headers(opts.headers).get("X-Eva-Model-View") === "launch-access") {
      accessChecks++;
      if (outage) return Response.json({ error: "Offline" }, { status: 503 });
      if (!older && !stale) {
        const { trust_modes, omp_session_trust, omp_primary, session_only_launch, omp_preset_tools } =
          await (await original(input, opts)).json();
        return Response.json({ launch_access: { trust_modes, omp_session_trust, omp_primary, session_only_launch, omp_preset_tools } });
      }
    }
    if ((opts.method || "GET") !== "GET") writes.push([target.pathname, JSON.parse(opts.body || "{}")]);
    if (missingLevel && target.pathname === "/api/local/work-level") return new Response("", { status: 503 });
    const response = await original(input, opts);
    if ((older || stale) && target.pathname === "/api/local/presets") {
      const report = await response.json();
      if (older) {
        delete report.omp_session_trust;
        delete report.session_only_launch;
      }
      if (stale) report.trust_modes.find(m => m.id === "experienced_engineer").allowed = true;
      return Response.json(report);
    }
    return response;
  };
  const launch = async () => {
    location.hash = "#/work";
    await wait(() => $('[data-work-launcher="p_notes"]'), "Work hub");
    $('[data-work-launcher="p_notes"]').click();
    await wait(() => $("#work-once-btn"), "new session");
    $('[data-harness="omp"]').click();
    await wait(() => !$("#work-once-btn").closest(".work-once").hidden || older || missingLevel, "OMP access choice");
  };
  const trust = () => $('input[name="work-launch-trust"]:checked')?.value;
  const once = () => $("#work-once-btn");
  const shown = el => el && el.getClientRects().length;
  const cancel = () => $('dialog[data-work-dialog="launcher"]').close();
  try {
    const before = await saved();
    await launch();
    $("#work-trust-strict").click();
    check(trust() === "strict" && !once().disabled, "expected strict access");
    const remember = $("#work-launch-remember");
    remember.click();
    once().click();
    check(trust() === "experienced_engineer" && once().textContent === "Undo" && !remember.checked && remember.disabled, "missing once");
    once().click();
    check(trust() === "strict" && !writes.length && !remember.checked && !remember.disabled, "undo failed");
    once().click();
    $('[data-harness="codex"]').click();
    check(!shown(once()) && trust() === "strict", "trust followed the agent");
    $('[data-harness="omp"]').click();
    check(once().textContent === "Use once" && trust() === "strict", "stale session choice");
    once().click();
    $("#work-trust-ask").click();
    check(once().textContent === "Use once" && trust() === "ask", "explicit trust ignored");
    once().click();
    const prompt = $("#work-launch-prompt");
    prompt.value = "Check the sample page.";
    prompt.dispatchEvent(new Event("input", { bubbles: true }));
    check(once().closest("dialog").scrollWidth <= once().closest("dialog").clientWidth + 1, "overflow");
    $('[data-launcher-submit="true"]').click();
    await wait(() => shown($("[data-composer-stop]")), "stop not visible");
    check(shown($("[data-session-interrupt]")) && $("[data-session-interrupt]").textContent === "Stop turn" &&
      shown($("[data-session-end]")), "unclear stop or end action");
    $("[data-composer-stop]").click();
    await wait(() => !shown($("[data-composer-stop]")), "stop not acknowledged");
    check(writes.length === 2 && writes[0][0] === url && writes[0][1].trust_mode === "experienced_engineer_once" &&
      writes[0][1].harness === "omp" && writes[0][1].project_id === "p_notes" &&
      !writes[0][1].omp_plugins && writes[1][0].endsWith("/interrupt"), "changed unrelated settings");
    check(JSON.stringify(await saved()) === JSON.stringify(before), "project preferences changed");
    missingLevel = true;
    await launch();
    await wait(() => !$('[data-launcher-submit="true"]').disabled, "unverified host level");
    check(!shown(once()), "offered hands-free work from cached safety level");
    cancel();
    missingLevel = false;
    await original("/api/local/work-level", {
      method: "PUT", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ level: "safe" }),
    });
    await launch();
    await wait(() => once()?.disabled && trust() === "strict", "did not respect Safe");
    check($("#work-once-hint").textContent.includes("Balanced"), "missing computer limit");
    cancel();
    stale = true;
    await launch();
    await wait(() => once()?.disabled && trust() === "strict", "stale presets overrode Safe");
    check($("#work-trust-experienced_engineer").disabled, "ordinary trust control contradicted Safe");
    cancel();
    stale = false;
    older = true;
    await launch();
    await wait(() => !$('[data-launcher-submit="true"]').disabled, "older daemon launcher");
    check(!shown(once()) && writes.length === 2 && !shown($("#work-launch-remember")) && !shown($("#work-launch-everything")) &&
      $("[data-launcher-submit]").textContent === "Start and save settings", "legacy launch did not disclose persistence");
    cancel();
    check(accessChecks > 0, "reused cached permissions without a check");
    outage = true;
    await launch();
    const submit = $("[data-launcher-submit]");
    await wait(() => $("[data-launcher-error]")?.textContent.includes("Could not check access"), "access failure not shown");
    check(submit.disabled && !shown(once()), "used cached permissions during outage");
    const draft = $("#work-launch-prompt");
    draft.value = "Keep this task while retrying";
    draft.dispatchEvent(new Event("input", { bubbles: true }));
    outage = older = false;
    $("[data-launcher-error] button").click();
    await wait(() => !submit.disabled, "could not retry after an access failure");
    check(draft.isConnected && draft.value.startsWith("Keep") && trust() === "strict" && writes.length === 2,
      "retry changed the draft or access");
    cancel();
    return "ok";
  } finally { window.fetch = original; }
})()
