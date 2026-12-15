// The preview is a real loopback server. Do not send private input to it.
(async () => {
  const original = window.fetch;
  const $ = sel => document.querySelector(sel);
  const check = (v, why) => { if (!v) throw new Error(why); };
  const wait = async (probe, task) => {
    const end = performance.now() + 5000;
    while (!probe()) {
      check(performance.now() < end, task);
      await new Promise(resolve => requestAnimationFrame(resolve));
    }
  };
  const api = "/api/local/plugins";
  const writes = [], errors = [];
  const catalog = async () => (await (await original(api)).json()).plugins;
  const row = id => $('[data-plugin-id="' + id + '"]');
  const form = id => $('[data-plugin-account-form="' + id + '"]');
  const account = id => $('[data-plugin-account-card="' + id + '"]');
  const privateValue = ["ghp", "A8z".repeat(12)].join("_");
  window.fetch = async (target, opts = {}) => {
    const url = new URL(target, location.href);
    check(url.origin === location.origin, "external contact");
    if ((opts.method || "GET") === "GET") {
      if (url.pathname !== api) return original(target, opts);
      const report = await (await original(target, opts)).json();
      // Stale setup instructions must stay hidden even for mixed-version clients.
      const sample = report.plugins.find(p => p.id === "calendar");
      sample.fields = [{ key: "secret", secret: true, required: true, label: "Unexpected field" }];
      sample.setup_steps = ["Unexpected instructions"];
      return Response.json(report);
    }
    const data = JSON.parse(opts.body || "{}");
    if (!url.pathname.startsWith(api + "/accounts") || !["POST", "PUT"].includes(opts.method) ||
        Object.keys(data.fields || {}).length || Object.keys(data.secrets || {}).length ||
        String(opts.body).includes(privateValue)) {
      errors.push("unexpected request");
      return Response.json({}, { status: 400 });
    }
    writes.push(opts.method);
    return original(target, opts);
  };
  const safe = box => check(!box.querySelector('input[type="password"],input[type="url"],input[type="file"],.plugin-cli-helper') &&
    !/personal access token|api key|app password|bot token|Unexpected (field|instructions)/i.test(box.textContent),
    "preview asked for real account details");
  try {
    location.hash = "#/plugins";
    await wait(() => $("#plugins-preview-note"), "missing notice");
    const initial = await catalog();
    check(initial.length === 5 && initial.every(p => p.preview && !p.fields.length && !p.setup_steps.length),
      "unexpected setup metadata");
    for (const id of ["github", "linear", "slack", "calendar", "gmail"]) {
      if (!row(id).open) row(id).querySelector("summary").click();
      // Re-render as a late tools refresh would, before the queued native toggle.
      $("#plugins-search-input").dispatchEvent(new Event("input", { bubbles: true }));
      await wait(() => form(id) || $('[data-plugin-add-open="' + id + '"]'), "missing account action for " + id);
      if (!form(id)) $('[data-plugin-add-open="' + id + '"]').click();
      await wait(() => form(id), "missing example form");
      safe(row(id));
      if (id === "github" || id === "linear") {
        const card = row(id).querySelector("[data-plugin-account-card]");
        const expected = id === "github" ? "Example" : "Offline example";
        check(card?.innerText.includes(expected) && !card.innerText.includes("Configured"),
          "example shown as a live connection");
      }
      check(form(id).innerText.includes("Example name") && form(id).innerText.includes("Add example"),
        "ambiguous account action");
      if (id !== "gmail") {
        row(id).querySelector("summary").click();
        await wait(() => !form(id), "form stayed open");
      }
    }
    const input = $("#plugin-form-gmail-label");
    input.value = privateValue;
    input.dispatchEvent(new InputEvent("input", { bubbles: true, inputType: "insertFromPaste" }));
    check(!input.value.includes(privateValue), "paste retained");
    input.value = privateValue;
    form("gmail").requestSubmit();
    check(!errors.length && !writes.length && !form("gmail").querySelector(".field-error")?.hidden,
      "private input submitted");
    input.value = "Morning";
    input.dispatchEvent(new Event("input", { bubbles: true }));
    form("gmail").requestSubmit();
    await wait(() => row("gmail")?.querySelector("[data-plugin-account-card]"), "example not added");
    const [saved] = (await catalog()).find(p => p.id === "gmail").accounts;
    check(saved.label === "Morning" && !saved.enabled_harnesses.length && !saved.allowed_tools.length,
      "unexpected account or permission");
    await wait(() => account(saved.id).textContent.includes("Try the GitHub example"), "example tools guidance");
    check(account(saved.id).textContent.includes("Example check passed") &&
      !/Test connection|Connection check/.test(account(saved.id).textContent), "false connection status");
    account(saved.id).querySelector("[data-plugin-edit-account]").click();
    await wait(() => form(saved.id), "missing edit");
    safe(form(saved.id));
    $("#plugin-form-" + saved.id + "-h-eva").click();
    form(saved.id).requestSubmit();
    await wait(() => !form(saved.id), "edit failed");
    const [changed] = (await catalog()).find(p => p.id === "gmail").accounts;
    check(changed.enabled_harnesses.join() === "eva" && !changed.allowed_tools.length &&
      !errors.length && writes.join() === "POST,PUT", "unexpected sharing or request");
    check(document.documentElement.scrollWidth <= innerWidth + 1, "overflow");
    return "ok";
  } finally { window.fetch = original; }
})()
