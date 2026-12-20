// The web interface must never turn a Google setup guide into a sign-in or
// redirect a saved project to a new model. No real account or CLI is used.
const preview = window.fetch;
const named = { name: "vertex-demo", model: "google-vertex/gemini-4-neon", source: "omp_config", harness: "omp", ready: true };
const lane = { kind: "lane", provider: "Google Vertex", label: "Cloud Demo", model: "gemini-4-neon",
  id: "cloud-demo", enabled:true, ready:true, detail:"unfiltered diagnostic", compatible_harnesses:["eva"] };
const prior = { ...account, id:"shared:studio", shared: true, model:"studio/demo", provider:"Compatible" };
const writes = [];
let first = false, profile = null, available = true, legacyPreset = false;
Object.assign(report, {
  model_connections:[prior], vendor_profiles:[], preferred_harness:"omp", omp_work_preset:"",
  default_harnesses:{ omp:{model_connection:prior.id, preset:"default", connection_id:prior.id} },
});
window.fetch = async (target, options) => {
  const path = new URL(target, location.href).pathname;
  const method = options?.method || "GET";
  if (method === "PUT") {
    const body = JSON.parse(options.body);
    writes.push(path);
    if (path === "/api/local/model-router/default") {
      expect(body.kind === "lane" && body.id === lane.id, "wrong target for native route");
      first = true;
      return json({ ok:true });
    }
    if (path === "/api/local/harness-defaults/omp-work") {
      expect(body.expected === report.omp_work_preset && body.preset === named.name &&
        Object.keys(body).length === 2, "wrong saved OMP preset or account fields");
      report.omp_work_preset = body.preset;
      return json({omp_work_preset:body.preset});
    }
  }
  if (path === "/api/local/model-router") return json({
    routes:[{...lane,is_first:first}, {kind:"shared_provider", id:"studio", connection_id:prior.id,
      compatible_harnesses:["omp","eva"], label:prior.label, model:prior.model, ready:true}],
    active_default:first ? lane : {kind:"shared_provider", id:"studio", label:"Studio"},
  });
  if (path === "/api/local/harness-defaults") return json({
    harnesses:[{id:"omp",label:"OMP"}],
    defaults:{local:{omp:legacyPreset ? {default_preset:"old-demo"} :
      {default_model:prior.model,default_account_id:prior.id,default_preset:"default"}}},
  });
  if (path === workPath && method === "POST") {
    creates.push(JSON.parse(options.body));
    return json({error:"review only"}, 409);
  }
  const response = await preview(target, options);
  if (path === "/api/local/presets") {
    const data = await response.json();
    data.presets = data.presets.filter(p => p.harness !== "omp" && !(p.harness === "eva" && p.active));
    if (available) data.presets.push(named);
    data.presets.push({source:"eva_lane", name:"lane:cloud-demo", harness:"eva", label:lane.label, ready:true, active:true});
    return json(data);
  }
  if (path === workPath && method === "GET") {
    const data = await response.json();
    if (data.projects) data.projects.find(p => p.id === "p_notes").last_profile = profile;
    return json(data);
  }
  return response;
};
location.hash = "#/models";
const route = "#models-who-answers .models-router-list .row";
const setButton = route + " button";
await ready(setButton);
const detail = query(route).textContent;
expect(detail.includes("ADC available") && detail.includes("Model access has not been tested") &&
  !detail.includes("unfiltered diagnostic"), "Vertex status overstated what Google sign-in proves");
query("#models-add-provider-btn").click();
const wizard = "#models-add-wizard";
(await ready(wizard + ' [data-provider="vertex"]')).click();
const guide = await ready("#vertex-guide");
for (const el of guide.querySelectorAll("details")) el.open = true;
expect(guide.textContent.includes("gcloud auth application-default login") &&
  guide.textContent.includes("/modelpreset save vertex") && !guide.querySelector("input"), "Google guide missing or asking for a credential");
expect(query(wizard).scrollWidth <= query(wizard).clientWidth + 1, "Google setup dialog overflow");
query(wizard + " .wizard-foot > button").click();
await ready(wizard + ' [data-provider="vertex"]');
query(wizard + " .wizard-foot .quiet").click();
query(setButton).click();
expect((await ready("#vertex-confirm")).textContent.includes("other agent defaults"), "no reset disclosure");
query("#vertex-confirm .wizard-foot .quiet").click();
expect(!writes.length && !accountActions.length, "cancel changed an account or native model");
query(setButton).click();
(await ready("#vertex-confirm .wizard-foot .primary")).click();
await waitForState(() => query(route)?.textContent.includes("First choice"), "saved first native choice");
expect(writes.length === 1 && first, "native save count");
location.hash = "#/models?tab=agents";
const picker = "#agent-default-omp-work", controls = "#omp-work-preference .models-agent-controls";
await ready(picker);
expect(query("#agent-default-omp").value === prior.id &&
  !query('#agent-default-omp option[value="vertex-demo"]'), "OMP Work preset offered as a regular account");
choose(picker, named.name);
query(controls + " button.btn:not([hidden])").click();
expect(query(picker).value === "" && writes.length === 1, "preset cancel wrote or changed the value");
choose(picker, named.name);
query(controls + " > button:last-child").click();
await waitForState(() => report.omp_work_preset === named.name && query(picker)?.value === named.name,
  "saved separate OMP Work preference");
expect(writes.length === 2 && query("#agent-default-omp").value === prior.id, "Work changed the Chat account");
const pin = "#work-launch-connection", preset = "#work-launch-preset", submit = "[data-launcher-submit]";
const launch = async (control = "launcher") => {
  location.hash = "#/work";
  (await ready('[data-work-' + control + '="p_notes"]')).click();
  await ready(preset);
};
const leave = async () => {
  query('dialog[data-work-dialog="launcher"]')?.close();
  location.hash = "#/today";
  await waitForState(() => !query('[data-work-launcher="p_notes"]'), "left Work");
};
await launch();
await waitForState(() => query(preset)?.value === named.name && !query(submit).disabled, "fresh OMP preset");
expect(!query(pin)?.value && query(preset + ' option[value="default"]'), "missing OMP default or unexpected account");
query(submit).click();
await waitForState(() => creates.length === 1, "OMP Work create");
expect(creates[0].preset === named.name && !creates[0].model_connection, "named preset forwarded a shared account");
await leave();
profile = {harness:"omp", preset:"default", model_connection:prior.id};
await launch();
await waitForState(() => query(pin)?.value === prior.id && !query(submit).disabled, "preserved project account");
expect(query(preset).value === "default", "changed pinned project preset");
await leave();
profile = null;
available = false;
await launch("start");
await ready('[data-launcher-submit][aria-busy="false"]');
expect(query(preset).value === named.name && query(submit).disabled && creates.length === 1,
  "missing preset silently changed to a different provider");
choose(preset, "default");
expect(!query(submit).disabled && !chatSends && !accountActions.length, "recovering OMP changed a sign-in");
await leave();
report.preferred_harness = "eva";
await launch();
expect(query(preset)?.value === "lane:cloud-demo", "reviewed launcher ignored the first native model");
await leave();
location.hash = "#/work";
const quick = await ready('[data-work-start="p_notes"]');
expect(quick.getAttribute("aria-label").includes("Cloud Demo"), "quick start hid the native model");
quick.click();
await waitForState(() => creates.length === 2, "quick start on an unpinned project");
expect(creates[1].harness === "eva" && creates[1].preset === "lane:cloud-demo" && !creates[1].model_connection,
  "quick start did not match the reviewed native model");
legacyPreset = true;
location.hash = "#/models?tab=agents";
await ready("#agent-default-omp");
query("#refresh-btn").click();
await waitForState(() => query("#agent-default-omp")?.closest(".models-agent-row")?.textContent.includes("Older preset"),
  "missing legacy OMP explanation");
expect(query("#agent-default-omp")?.value === prior.id && writes.length === 2,
  "ignored legacy OMP preset hid the actual shared account or wrote a new default");
