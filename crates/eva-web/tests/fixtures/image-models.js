// The choice belongs to the computer. Listing options and checking accounts never generates an image.
(async () => {
  const original = window.fetch;
  const panel = () => document.querySelector("#models-images");
  const field = name => document.getElementById("models-image-" + name);
  const models = ["off", "automatic", "codex", "antigravity", "gemini-nano-banana-3", "gemini-nano-banana-2.1", "gemini-3-pro-image"];
  const stale = "The image settings changed elsewhere. Refresh before saving.";
  const assert = (ok, why) => { if (!ok) throw new Error(innerWidth + "px: " + why); };
  const status = () => field("status")?.textContent || "";
  const wait = (ready, what) => menuKit.until(ready, () => what + " at " + innerWidth + "px. " + status());
  const edit = (name, value) => {
    const control = field(name);
    assert(!control.disabled, name + " is disabled");
    control.value = value;
    control.dispatchEvent(new Event("input", { bubbles: true }));
    control.dispatchEvent(new Event("change", { bubbles: true }));
  };
  const fits = () => {
    assert(document.documentElement.scrollWidth <= innerWidth + 1, "page overflows");
    for (const id of ["choice", "check", "limit", "mcp", "whatsapp", "save"]) {
      const rect = field(id).getBoundingClientRect();
      assert(rect.width && rect.left >= -1 && rect.right <= innerWidth + 1, id + " is hidden or clipped");
      if (innerWidth < 500) {
        const target = field(id).type === "checkbox" ? field(id).closest("label") : field(id);
        assert(target.getBoundingClientRect().height >= 36, id + " is too small to tap");
      }
    }
  };
  const enabled = () => [...field("choice").options].filter(o => !o.disabled).map(o => o.value).sort().join();
  const same = (choice, expected) => Object.keys(choice).length === Object.keys(expected).length &&
    Object.entries(expected).every(([key, value]) => choice[key] === value);
  let choice = { model: "off", daily_limit: 20, mcp: false, whatsapp: false, revision: 0 };
  let ready = { codex: false, antigravity: true, vertex: false };
  let reads = 0, release;
  const checks = [], saves = [], unexpected = [];
  window.fetch = async (target, options = {}) => {
    const url = new URL(target.url || target, location.href);
    if (url.origin !== location.origin) throw new Error("external request");
    if (url.pathname !== "/api/local/image-models") return original.call(window, target, options);
    if ((options.method || "GET") === "GET") {
      reads++;
      return Response.json({ choice });
    }
    const body = JSON.parse(options.body);
    if (options.method === "POST" && same(body, { action: "check" })) {
      checks.push(body);
      return Response.json(ready);
    }
    if (options.method !== "POST" || !same(body, { action: "save", choice: body.choice }) || !body.choice) {
      unexpected.push(body);
      return Response.json({ error: "Unexpected request" }, { status: 400 });
    }
    saves.push(body.choice);
    if (saves.length === 1) await new Promise(resolve => { release = resolve; });
    if (body.choice.revision !== choice.revision) {
      return Response.json({ code: "image_settings", error: stale }, { status: 409 });
    }
    choice = { ...body.choice, revision: choice.revision + 1 };
    if (choice.model === "off") choice.mcp = choice.whatsapp = false;
    return Response.json({ choice });
  };
  const show = async () => {
    const before = reads;
    location.hash = "#/models";
    await wait(() => panel()?.querySelector("summary"), "image settings missing");
    if (!panel().open) panel().querySelector("summary").click();
    await wait(() => reads > before && field("choice")?.value === choice.model && !field("check")?.disabled, "loading saved settings");
    fits();
  };
  const checkAccounts = async expected => {
    const count = checks.length;
    field("check").click();
    await wait(() => checks.length > count && !field("check").disabled, "checking image accounts");
    assert(enabled() === [...expected].sort().join(), "wrong models after check: " + enabled());
    fits();
  };
  try {
    await show();
    assert(enabled() === [...models].sort().join(), "missing image models before check");
    assert(field("limit").value === "20" && !field("mcp").checked && !field("whatsapp").checked, "unexpected default grants");
    assert(["limit", "mcp", "whatsapp"].every(id => field(id).disabled), "Off let an audience be added");
    assert(!checks.length && !saves.length, "opening Models contacted an account or wrote settings");
    await checkAccounts(["off", "automatic", "antigravity"]);
    ready = { codex: false, antigravity: false, vertex: true };
    await checkAccounts(["off", ...models.slice(4)]);
    edit("choice", "gemini-3-pro-image");
    assert(panel().textContent.includes("bills") && !field("save").disabled, "the billed project was not explained");
    ready = { codex: false, antigravity: false, vertex: false };
    await checkAccounts(["off"]);
    assert(field("save").disabled && field("choice").value === "gemini-3-pro-image", "a lost account changed or silently saved the choice");
    ready = { codex: true, antigravity: false, vertex: false };
    await checkAccounts(["off", "automatic", "codex"]);
    assert(!saves.length && checks.length === 4 && field("choice").value === "gemini-3-pro-image", "a check changed the choice");

    edit("choice", "codex");
    for (const invalid of ["0", "1001", "3.5", ""]) {
      edit("limit", invalid);
      assert(!field("limit").checkValidity(), "accepted invalid daily limit " + invalid);
    }
    edit("limit", "7");
    field("mcp").click();
    assert(!field("whatsapp").checked && !saves.length, "MCP granted WhatsApp access or saved the draft");
    field("save").click();
    await wait(() => release, "saving first choice");
    assert(field("save").disabled, "can save a second time before confirmation");
    release();
    await wait(() => choice.revision === 1 && !field("choice").disabled, "confirming the first save");
    assert(same(saves[0], { model: "codex", daily_limit: 7, mcp: true, whatsapp: false, revision: 0 }), "wrong model, budget or audiences");

    // A second tab changes the saved settings while this form still has the previous revision.
    choice = { ...choice, model: "antigravity", daily_limit: 3, revision: 2 };
    field("whatsapp").click();
    field("save").click();
    await wait(() => status().includes(stale), "missing conflict or false success");
    assert(saves.length === 2 && same(saves[1], { ...saves[0], whatsapp: true, revision: 1 }), "stale save was retried or lost the confirmed revision");
    assert(!choice.whatsapp && choice.revision === 2, "stale grants overwrote the owner's settings");
    fits();

    const reload = [...panel().querySelectorAll("button")].find(button => button.textContent === "Reload settings");
    const count = reads;
    reload.click();
    await wait(() => reads > count && field("choice").value === "antigravity" && !field("save").disabled, "reloading changed settings");
    assert(enabled() === [...models].sort().join() && !status().includes(stale), "old check or error survived reload");
    assert(field("limit").value === "3" && field("mcp").checked && !field("whatsapp").checked, "refresh lost the other tab's settings");
    edit("choice", "off");
    field("save").click();
    await wait(() => choice.revision === 3 && !field("mcp").checked && !field("whatsapp").checked, "turning off grants");
    assert(choice.model === "off" && saves.length === 3 && !unexpected.length, "unexpected settings request");
    return "ok";
  } catch (error) {
    return error.stack || String(error);
  } finally {
    window.fetch = original;
  }
})()
