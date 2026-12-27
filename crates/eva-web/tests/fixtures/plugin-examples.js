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
  const page = id => $('[data-app-page="' + id + '"]');
  const saved = id => $('[data-your-plugin="' + id + '"]');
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
    if (!url.pathname.startsWith(api + "/") || opts.method !== "POST" ||
        Object.keys(data.fields || {}).length || Object.keys(data.secrets || {}).length ||
        String(opts.body).includes(privateValue)) {
      errors.push("unexpected request");
      return Response.json({}, { status: 400 });
    }
    writes.push(url.pathname.slice(api.length + 1).split("/").pop());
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
    for (const id of ["github", "linear", "slack"]) {
      const [example] = initial.find(p => p.id === id).accounts;
      check(saved(example.id)?.innerText.includes(id === "linear" ? "Offline example" : "Example"), "example shown as a live connection");
    }
    for (const id of ["calendar", "gmail"]) {
      if (!row(id).open) row(id).querySelector("summary").click();
      // Re-render as a late tools refresh would, before the queued native toggle.
      $("#plugins-search-input").dispatchEvent(new Event("input", { bubbles: true }));
      await wait(() => form(id) || $('[data-plugin-add-open="' + id + '"]'), "missing account action for " + id);
      if (!form(id)) $('[data-plugin-add-open="' + id + '"]').click();
      await wait(() => form(id), "missing example form");
      safe(row(id));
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
    await wait(() => location.hash.startsWith("#/plugins?app="), "example not added");
    const [added] = (await catalog()).find(p => p.id === "gmail").accounts;
    check(added.label === "Morning" && !added.allowed_tools.length, "unexpected account or permission");
    await wait(() => page(added.id)?.textContent.includes("Eva has not seen its tools yet"), "the page of an example without tools");
    check(!/Test connection|Connection check/.test(page(added.id).textContent), "false connection status");
    const [github] = (await catalog()).find(p => p.id === "github").accounts;
    location.hash = "#/plugins?app=" + github.id;
    const rule = (part, word) => page(github.id)?.querySelector('[data-rule-of="' + part + '"] [data-rule="' + word + '"]');
    await wait(() => rule("reads", "allow"), "the rows of an example");
    rule("changes", "off").click();
    await wait(() => rule("changes", "off").getAttribute("aria-pressed") === "true", "a choice in the preview");
    rule("changes", "allow").click();
    await wait(() => rule("changes", "allow").getAttribute("aria-pressed") === "true", "a second choice");
    const [changed] = (await catalog()).find(p => p.id === "github").accounts;
    check(changed.allowed_tools.join() === "list_issues,read_pr,create_issue,add_comment", "the list of plugins names other tools: " + changed.allowed_tools);
    check(!errors.length && writes.join() === "accounts,check,access,access", "unexpected request: " + writes);
    check(document.documentElement.scrollWidth <= innerWidth + 1, "overflow");
    return "ok";
  } finally { window.fetch = original; }
})()
