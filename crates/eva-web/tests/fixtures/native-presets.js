(async () => {
  const expect = (ok, why) => { if (!ok) throw new Error(why); };
  const wait = boxKit.until;
  const q = selector => document.querySelector(selector);
  const action = text => [...document.querySelectorAll("dialog[open] button")].find(node => node.textContent === text);
  const fits = () => {
    for (const node of document.querySelectorAll("dialog[open], dialog[open] .dialog-body, .models-hub-view")) {
      expect(node.scrollWidth <= node.clientWidth + 1, node.className + " scrolls sideways");
    }
  };
  const prior = window.fetch;
  const writes = [];
  let reads = 0;
  let catalog = { roles: ["planner", "reviewer", "researcher"], tools: ["list_dir","read_file","search_files","search_web","read_page"], revision: "0", active: null, presets: [], lanes: [
    { id: "local-main", label: "Example" }, { id: "local-worker", label: "Example" },
  ] };
  const json = (body, status = 200) => new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });
  window.fetch = async (path, opts = {}) => {
    if (path === "/api/local/model-router") return json({ ...await (await prior(path, opts)).json(),
      active_native_preset: catalog.presets.find(p => p.name === catalog.active) || null });
    if (path !== "/api/local/native-presets") return prior(path, opts);
    if (opts.method === "GET") return ++reads === 1 ? json({ error: "Owners only." }, 403) : json(catalog);
    expect(opts.method === "POST", "wrong method");
    const { revision, change: body } = JSON.parse(opts.body);
    writes.push(body);
    if (revision !== catalog.revision) return json({ code: "native_presets_changed", error: "Native presets changed." }, 409);
    if (writes.length === 1) return json({ error: "Try a different name." }, 400);
    catalog.revision = String(Number(catalog.revision) + 1);
    if (body.action === "add") catalog.presets.push(body.preset);
    if (body.action === "use") catalog.active = body.name;
    if (body.action === "clear") catalog.active = null;
    if (body.action === "remove") catalog.presets = catalog.presets.filter(p => p.name !== body.name);
    return json(catalog);
  };

  location.hash = "#/models";
  await wait(() => q("#models-native-presets"), "Models");
  expect(!reads, "loading Models fetched Native settings");
  q("#models-native-presets").click();
  await wait(() => action("Try again"), "access error missing");
  expect(!action("Save preset") && !writes.length, "failed load looked empty");
  action("Try again").click();
  await wait(() => action("Save preset"), "new preset");
  const fields = q("#native-preset-form").elements;
  fits();
  fields.name.value = "day";
  fields.primary.value = "local-main";
  fields.worker.value = "local-worker";
  action("Save preset").click();
  await wait(() => q("dialog[open]").innerText.includes("Try a different name."), "backend error");
  expect(fields.name.value === "day" && fields.worker.value === "local-worker", "failed write discarded changes");
  fields.name.value = "daily";
  for (const group of document.querySelectorAll("#native-preset-form details")) group.open = true;
  fields.reviewer.value = "local-main";
  fields.read_file.value = "local-worker";
  fits();
  action("Save preset").click();
  await wait(() => action("Use as default"), "saved preset");
  const dialog = q("dialog[open]");
  expect(writes[1].preset.routes.reviewer === "local-main" && writes[1].preset.routes.read_file === "local-worker", "specialists were lost");
  expect(dialog.innerText.includes("reviewer") && dialog.innerText.includes("read_file"), "missing route preview");
  expect(writes.length === 2 && !catalog.active, "save also changed the default");
  expect(writes[1].preset.primary === "local-main" && writes[1].preset.worker === "local-worker", "labels replaced model IDs");
  expect(dialog.innerText.includes("local-worker") && dialog.innerText.includes("read-only"), "no worker details");
  fits();
  // The CLI replaced this name with a different worker after the dialog opened.
  delete catalog.presets[0].worker;
  catalog.revision = "2";
  action("Use as default").click();
  await wait(() => action("Reload presets"), "stale selection was not rejected");
  expect(!catalog.active && !action("Use as default"), "could activate an unreviewed worker");
  action("Reload presets").click();
  await wait(() => action("Use as default"), "updated choices");
  expect(!catalog.active && writes.length === 3 && dialog.innerText.includes("Same as main"), "reload replayed the stale selection or kept its worker");
  action("Use as default").click();
  await wait(() => action("Clear default"), "active preset");
  expect(!action("Remove") && catalog.active === "daily" && dialog.innerText.includes("Default · daily"), "wrong default");
  expect(q("#models-native-presets").textContent.includes("daily"), "Models does not show the selected preset");
  action("New preset").click();
  const next = q("#native-preset-form").elements;
  next.name.value = "single";
  next.primary.value = "local-main";
  action("Save preset").click();
  await wait(() => action("Use as default"), "preset without a worker");
  expect(!("worker" in writes.at(-1).preset) && catalog.active === "daily", "saving changed the worker or default");
  action("Remove").click();
  action("Cancel").click();
  expect(catalog.presets.length === 2, "cancel removed the preset");
  action("Remove").click();
  action("Remove preset").click();
  await wait(() => action("Clear default"), "removed inactive preset");
  action("Clear default").click();
  await wait(() => action("Use as default"), "clear returned to automatic");
  expect(!catalog.active && catalog.presets.length === 1 && writes.at(-1).action === "clear", "clear lost the saved preset");
  expect(!q("#models-native-presets").textContent.includes("daily"), "Models still shows cleared preset");
  action("Close").click();
  await wait(() => !dialog.isConnected, "dialog retained");
  catalog = { ...catalog, active: "daily", lanes: [] };
  location.hash = "#/models?tab=library";
  await wait(() => q("#models-search") && q("#models-native-presets").textContent.includes("daily"), "model library selection");
  expect(reads === 3, "library fetched Native settings eagerly");
  q("#models-native-presets").click();
  await wait(() => action("Clear default"), "selection changed in the CLI not shown");
  expect(reads === 4 && !action("New preset") && q("dialog[open]").innerText.includes("unavailable"), "missing model not explained");
  action("Clear default").click();
  await wait(() => action("Remove"), "unavailable default could not be cleared");
  expect(!action("Use as default"), "can use a missing model");
  fits();
  location.hash = "#/settings";
  await wait(() => !q("dialog[open]"), "owner data remained after navigation");
  return "ok";
})()
