// The web interface must never turn a Google setup guide into a sign-in or
// redirect a saved project to a new model. No real account or CLI is used.
const preview = window.fetch;
const named = { name: "vertex-demo", model: "google-vertex/gemini-4-neon", source: "omp_config", harness: "omp", ready: true };
const lane = { kind: "lane", provider: "Google Vertex", label: "Cloud Demo", model: "gemini-4-neon",
  id: "cloud-demo", enabled:true, ready:true, detail:"unfiltered diagnostic", compatible_harnesses:["eva"] };
const prior = { ...account, id:"shared:studio", shared: true, model:"studio/demo", provider:"Compatible" };
const writes = [];
const menu = { accounts: [menuKit.account("google", "Google Vertex", ["harness", "Eva Native"], [
  menuKit.row(lane.id, "Cloud Demo", { engine:"harness", model:"lane:" + lane.id, work:{ harness:"eva", preset:"lane:" + lane.id, model_connection:"", model:"" } })],
  { kind:"google", kind_label:"Google Cloud sign-in", detail:"Google sign-in found. Model access has not been tested." })] };
let first = false, profile = null, available = true, legacyPreset = false;
const vertexCalls = [];
let vertexState = { stored: true, gcloud_missing: false, checked: null, project: "", location: "global", key_saved: false, saved: [], configured: [] };
let refuseKey = "", refuseKeyFile = "", refuseSa = "", keyFileWarning = null, saWarning = null, vertexDelay = null;
Object.assign(report, {
  model_connections:[prior], vendor_profiles:[], preferred_harness:"omp", omp_work_preset:"",
  default_harnesses:{ omp:{model_connection:prior.id, preset:"default", connection_id:prior.id} },
});
window.fetch = async (target, options) => {
  const path = new URL(target, location.href).pathname;
  const method = options?.method || "GET";
  const listed = menuKit.answer(menu, new URL(target, location.href), options);
  if (listed) return listed;
  if (path === "/api/agents/vertex" && method === "POST") {
    const body = JSON.parse(options.body);
    vertexCalls.push(body);
    if (body.action === "status") return json({ ...vertexState, saved: [...vertexState.saved], configured: [...vertexState.configured] });
    if (body.action === "levels") return json({ levels: ["low", "medium", "high", ...(body.model.includes("neon") ? ["xhigh"] : [])] });
    if (body.action === "save_key") {
      if (vertexDelay) await vertexDelay;
      if (refuseKey) return json({ error: refuseKey }, 400);
      const id = "key_" + String(vertexState.saved.length + 1).padStart(32, "0");
      vertexState.key_saved = true;
      vertexState.saved.unshift({ id, key: true, target: { project: "", location: "global", model: body.model, effort: body.effort } });
      return json({ id, ok: true, effort: body.effort });
    }
    if (body.action === "save_key_file") {
      if (vertexDelay) await vertexDelay;
      if (refuseKeyFile) return json({ error: refuseKeyFile }, 400);
      const id = "gemini" + (vertexState.configured.length ? "-" + (vertexState.configured.length + 1) : "");
      vertexState.configured.unshift({ id, key: true, service_account: false, target: { project: "", location: "global", model: body.model, effort: body.effort }, enabled: true });
      return json({ id, ok: true, effort: body.effort, warning: keyFileWarning });
    }
    if (body.action === "save_credentials_file") {
      if (vertexDelay) await vertexDelay;
      if (refuseSa) return json({ error: refuseSa }, 400);
      const id = "gemini-sa" + (vertexState.configured.length ? "-" + (vertexState.configured.length + 1) : "");
      const loc = body.location || "global";
      // Daemon deliberately keeps SA project_id out of both overview() and the JSON response.
      vertexState.configured.unshift({ id, key: false, service_account: true, target: { project: "", location: loc, model: body.model, effort: body.effort }, enabled: true });
      return json({ id, ok: true, effort: body.effort, warning: saWarning, location: loc });
    }
    if (body.action === "save") {
      const id = "adc_" + String(vertexState.saved.length + 1).padStart(32, "a");
      vertexState.saved.unshift({ id, target: { ...body.target } });
      return json({ id, ok: true, effort: body.target.effort });
    }
    if (body.action === "remove") {
      const idx = vertexState.saved.findIndex(r => r.id === body.id);
      const [gone] = idx >= 0 ? vertexState.saved.splice(idx, 1) : [];
      const keyRemoved = Boolean(gone?.key && !vertexState.saved.some(r => r.key));
      if (keyRemoved) vertexState.key_saved = false;
      return json({ ok: true, ...(keyRemoved ? { key_removed: true } : {}) });
    }
  }
  if (method === "PUT") {
    const body = JSON.parse(options.body);
    writes.push(path);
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
    data.presets.push({source:"eva_lane", name:"lane:cloud-demo", harness:"eva", label:lane.label, ready:true, active:true},
      {source:"eva_lane", name:"lane:desk-demo", harness:"eva", label:"Desk Demo", ready:true,
        thinking_level:"medium", thinking_levels:["low","medium","high","default"]});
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
const google = '#models-other-accounts [data-account="google"]';
await ready(google + " .account-models");
await menuKit.until(() => query(google).textContent.includes("1 model"), "the Google account shows no number of models");
expect(query(google).textContent.includes("Model access has not been tested") &&
  !document.body.textContent.includes("unfiltered diagnostic"), "Vertex status overstated what Google sign-in proves");
query("#models-add-provider-btn").click();
const wizard = "#models-add-wizard";
const vertexCard = await ready(wizard + ' [data-provider="vertex"]');
expect(vertexCard.textContent.includes("Gemini with an API key or Google Cloud sign-in"), "wrong Vertex card subtitle");
vertexCard.click();
const guide = await ready("#vertex-guide");
for (const el of guide.querySelectorAll("details")) el.open = true;
expect(guide.querySelector("details summary")?.textContent === "With an API key" &&
  guide.textContent.includes("eva lanes add vertex --service vertex --model gemini-4-neon --key-from-vault") &&
  guide.textContent.includes("gcloud auth application-default login") &&
  guide.textContent.includes("Never paste the output of gcloud into Eva.") &&
  !guide.textContent.includes("Never paste credentials into Eva.") &&
  guide.textContent.includes("/modelpreset save vertex") && !guide.querySelector("input"), "Google guide missing or asking for a credential");
expect(query(wizard).scrollWidth <= query(wizard).clientWidth + 1, "Google setup dialog overflow");
query(wizard + " .wizard-foot > button").click();
await ready(wizard + ' [data-provider="vertex"]');
query(wizard + " .wizard-foot .quiet").click();

// Vertex sheet: API key default, validation, refusal, save, reuse, key_removed and Google sign-in path.
const sheet = () => [...document.querySelectorAll("dialog[open]")].pop();
const sheetBtn = (text) => [...(sheet()?.querySelectorAll("button") || [])].find(b => b.textContent.trim() === text);
const setInput = (node, value, ev = "input") => {
  node.value = value;
  node.dispatchEvent(new Event(ev, { bubbles: true }));
};
const noLeak = (secret) => {
  expect(!document.documentElement.textContent.includes(secret), "key leaked into document text");
  expect(!location.href.includes(secret), "key leaked into address");
  expect(!Object.entries(localStorage).flat().join("\n").includes(secret), "key leaked into localStorage");
  expect(!Object.entries(sessionStorage).flat().join("\n").includes(secret), "key leaked into sessionStorage");
};
const openManage = () => query(google + ' button[aria-label^="Manage "]').click();
const lastCall = (action) => vertexCalls.filter(c => c.action === action).at(-1);
openManage();
const apiKeyInput = await ready("dialog[open] #vertex-api-key");
await waitForState(() => query('dialog[open] [aria-label="Reasoning"]')?.value === "high", "new Vertex model starts at High");
const modeGroup = sheet().querySelector('[role="group"][aria-label="Sign-in method"]');
const modeLabels = [...(modeGroup?.querySelectorAll("button") || [])].map(b => b.textContent.trim());
expect(JSON.stringify(modeLabels) === JSON.stringify(["API key", "Service account file", "Google sign-in (runs out from time to time)"]),
  "wrong Vertex sign-in choices: " + JSON.stringify(modeLabels));
expect(sheetBtn("API key")?.getAttribute("aria-pressed") === "true" &&
  sheetBtn("Service account file")?.getAttribute("aria-pressed") === "false" &&
  sheetBtn("Google sign-in (runs out from time to time)")?.getAttribute("aria-pressed") === "false", "API key should be chosen by default");
expect(apiKeyInput.type === "password" && apiKeyInput.getAttribute("autocomplete") === "off" &&
  apiKeyInput.getAttribute("spellcheck") === "false" && apiKeyInput.placeholder === "", "wrong API key field attributes");
const keyFileInput = query("dialog[open] #vertex-key-file");
expect(keyFileInput && keyFileInput.value === "" && keyFileInput.getAttribute("autocomplete") === "off" &&
  keyFileInput.getAttribute("spellcheck") === "false", "wrong API key file field attributes");
expect(sheet().textContent.includes("Eva keeps it in the credential vault of this computer and never shows it again. Google Cloud charges for use.") &&
  !query("#vertex-project") && !query("#vertex-region"), "API key form fields or hint wrong");
expect(sheet().scrollWidth <= sheet().clientWidth + 1, "Vertex sheet overflow");
sheetBtn("Save").click();
await waitForState(() => sheet().textContent.includes("Paste an API key or enter a key file path first."), "empty key note");
expect(!vertexCalls.some(c => c.action === "save_key" || c.action === "save_key_file"), "empty key sent a request");

const demoKey = "demo-google-key-1";
// Reject filling both a key file path and a pasted API key at the same time.
setInput(keyFileInput, "~/keys/both-demo.key");
setInput(apiKeyInput, demoKey);
sheetBtn("Save").click();
await waitForState(() => sheet().textContent.includes("Use either a key file path or a pasted API key, not both."), "both key and file note");
expect(!vertexCalls.some(c => c.action === "save_key" || c.action === "save_key_file"), "both key and file sent a request");
noLeak(demoKey);
noLeak("~/keys/both-demo.key");
setInput(keyFileInput, "");
setInput(apiKeyInput, demoKey);
refuseKey = "Google refused this API key. Check it in the Google Cloud console.";
let releaseKey;
vertexDelay = new Promise(resolve => { releaseKey = resolve; });
sheetBtn("Save").click();
await waitForState(() => sheet().textContent.includes("Asking Google…"), "saving note");
releaseKey();
vertexDelay = null;
await waitForState(() => sheet().textContent.includes(refuseKey) && !sheetBtn("Save").disabled, "refused key note");
expect(JSON.stringify(lastCall("save_key")) === JSON.stringify({ action: "save_key", key: demoKey, model: "gemini-4-neon", effort: "high" }),
  "wrong refused save_key body: " + JSON.stringify(lastCall("save_key")));
expect(query("#vertex-api-key").value === demoKey, "refused key cleared the field");
noLeak(demoKey);

refuseKey = "";
sheetBtn("Save").click();
await waitForState(() => sheet().textContent.includes("Model saved.") && sheetBtn("Use in chat") && !sheetBtn("Save").disabled, "saved key model");
expect(JSON.stringify(lastCall("save_key")) === JSON.stringify({ action: "save_key", key: demoKey, model: "gemini-4-neon", effort: "high" }),
  "wrong save_key body: " + JSON.stringify(lastCall("save_key")));
expect(query("#vertex-api-key").value === "" &&
  query("#vertex-api-key").placeholder === "Saved. Leave empty to use it again.", "API key field not cleared or placeholder not updated");
expect(sheet().textContent.includes("API key · "), "saved key entry missing API key label");
noLeak(demoKey);

// Reuse the saved key with an empty field: request omits `key`.
setInput(query("#vertex-model"), "gemini-4-carbon", "change");
await waitForState(() => query('dialog[open] [aria-label="Reasoning"] option[value="high"]'), "carbon levels");
choose('dialog[open] [aria-label="Reasoning"]', "high");
sheetBtn("Save").click();
await waitForState(() => [...sheet().querySelectorAll("button")].filter(b => b.textContent.trim() === "Use in chat").length === 2 && !sheetBtn("Save").disabled,
  "second key model");
expect(JSON.stringify(lastCall("save_key")) === JSON.stringify({ action: "save_key", model: "gemini-4-carbon", effort: "high" }),
  "reused key request wrong: " + JSON.stringify(lastCall("save_key")));

// Remove one key model (key stays), then the last one (key_removed: true).
sheetBtn("Remove").click();
sheetBtn("Remove model").click();
await waitForState(() => [...sheet().querySelectorAll("button")].filter(b => b.textContent.trim() === "Use in chat").length === 1 && !sheetBtn("Save").disabled,
  "first key model removed");
expect(query("#vertex-api-key").placeholder === "Saved. Leave empty to use it again.", "placeholder lost while key remains");
sheetBtn("Remove").click();
sheetBtn("Remove model").click();
await waitForState(() => sheet().textContent.includes("Model and API key removed.") && !sheetBtn("Save").disabled, "key_removed note");
expect(query("#vertex-api-key").placeholder === "", "placeholder kept after key_removed");

// Key file path: refusal keeps input without leaking, then valid save sends save_key_file, shows warning, and clears path.
const demoKeyPath = "~/keys/private-demo.key";
setInput(query("#vertex-key-file"), demoKeyPath);
refuseKeyFile = "The API key file was not found.";
sheetBtn("Save").click();
await waitForState(() => sheet().textContent.includes(refuseKeyFile) && !sheetBtn("Save").disabled, "refused key file note");
expect(query("#vertex-key-file").value === demoKeyPath, "refused key file cleared the field");
noLeak(demoKeyPath);

refuseKeyFile = "";
keyFileWarning = "Warning: other users can read this file (mode 0644); run chmod 600 to keep it private.";
sheetBtn("Save").click();
await waitForState(() => sheet().textContent.includes("API key file saved to eva.toml.") && !sheetBtn("Save").disabled, "key file saved note");
expect(JSON.stringify(lastCall("save_key_file")) === JSON.stringify({ action: "save_key_file", path: demoKeyPath, model: "gemini-4-carbon", effort: "high" }),
  "wrong save_key_file body: " + JSON.stringify(lastCall("save_key_file")));
expect(query("#vertex-key-file").value === "" && query("#vertex-api-key").placeholder === "",
  "key file field not cleared or vault placeholder wrongly set");
expect(sheet().querySelector(".studio-note.warn")?.textContent.includes("mode 0644"),
  "missing key file permission warning");
expect(sheet().textContent.includes("From eva.toml") && sheet().textContent.includes("API key · global · high"),
  "key file card missing label");
noLeak(demoKeyPath);
keyFileWarning = null;

// Service account file path: switch, empty check, refusal, save with warning, no project/path leak, and Copy settings.
const saChoice = sheetBtn("Service account file");
saChoice.focus();
saChoice.click();
await ready("#vertex-credentials-file");
expect(!query("#vertex-api-key") && !query("#vertex-key-file") && !query("#vertex-project") &&
  saChoice.getAttribute("aria-pressed") === "true" && document.activeElement === saChoice,
  "Service account switch failed or lost focus");
expect(query("#vertex-credentials-file").value === "" && query("#vertex-sa-project").value === "",
  "Service account fields should start empty");
expect(sheet().scrollWidth <= sheet().clientWidth + 1, "Service account sheet overflow");
sheetBtn("Save").click();
await waitForState(() => sheet().textContent.includes("Enter the path to your service account JSON file."), "empty sa path note");
expect(!vertexCalls.some(c => c.action === "save_credentials_file"), "empty sa path sent a request");

const demoSaPath = "~/keys/demo-private-sa.json";
setInput(query("#vertex-credentials-file"), demoSaPath);
refuseSa = 'That JSON file is not a Google service account (expected "type": "service_account").';
sheetBtn("Save").click();
await waitForState(() => sheet().textContent.includes(refuseSa) && !sheetBtn("Save").disabled, "refused sa note");
expect(query("#vertex-credentials-file").value === demoSaPath, "refused sa cleared the field");
noLeak(demoSaPath);

refuseSa = "";
saWarning = "Warning: other users can read this file (mode 0644); run chmod 600 to keep it private.";
setInput(query("#vertex-region"), "us-central1");
sheetBtn("Save").click();
await waitForState(() => sheet().textContent.includes("Service account file saved to eva.toml.") && !sheetBtn("Save").disabled, "sa file saved note");
expect(JSON.stringify(lastCall("save_credentials_file")) === JSON.stringify({
  action: "save_credentials_file", path: demoSaPath, project: "", location: "us-central1", model: "gemini-4-carbon", effort: "high",
}), "wrong save_credentials_file body: " + JSON.stringify(lastCall("save_credentials_file")));
expect(query("#vertex-credentials-file").value === "" && query("#vertex-sa-project").value === "",
  "service account fields not cleared after save");
expect(sheet().querySelector(".studio-note.warn")?.textContent.includes("mode 0644"),
  "missing service account permission warning");
expect(sheet().textContent.includes("Service account · us-central1 · high"),
  "service account card missing Service account label");
noLeak(demoSaPath);
saWarning = null;

// Copy settings on a service account card switches back to Service account file mode with its region and model.
sheetBtn("API key").click();
await ready("#vertex-api-key");
sheetBtn("Copy settings").click();
await ready("#vertex-credentials-file");
expect(sheetBtn("Service account file")?.getAttribute("aria-pressed") === "true" &&
  query("#vertex-region").value === "us-central1" && query("#vertex-model").value === "gemini-4-carbon",
  "Copy settings on service account card did not switch to service account mode");

// Google Cloud sign-in path still sends {"action":"save","target":...}.
const googleChoice = sheetBtn("Google sign-in (runs out from time to time)");
googleChoice.focus();
googleChoice.click();
await ready("#vertex-project");
expect(!query("#vertex-api-key") && !query("#vertex-credentials-file") &&
  googleChoice.getAttribute("aria-pressed") === "true" && document.activeElement === googleChoice,
  "Google sign-in switch failed or lost focus");
setInput(query("#vertex-project"), "demo-project");
setInput(query("#vertex-region"), "global");
setInput(query("#vertex-model"), "gemini-4-neon", "change");
await waitForState(() => query('dialog[open] [aria-label="Reasoning"] option[value="xhigh"]'), "neon levels");
choose('dialog[open] [aria-label="Reasoning"]', "");
sheetBtn("Save model").click();
await waitForState(() => sheet().textContent.includes("Model saved. Existing defaults stay in place.") && !sheetBtn("Save model").disabled, "Google model saved");
expect(JSON.stringify(lastCall("save")) === JSON.stringify({ action: "save", target: { project: "demo-project", location: "global", model: "gemini-4-neon", effort: "" } }),
  "wrong Google save body: " + JSON.stringify(lastCall("save")));
expect(sheet().textContent.includes("demo-project · global"), "Google entry missing project");
sheetBtn("Done").click();
await waitForState(() => !query("dialog.studio-sheet"), "Vertex sheet closed");

// Existing service account file (with no API key) takes precedence over Google sign-in; closing clears typed path.
vertexState.configured = vertexState.configured.filter(r => r.service_account);
openManage();
const closingSaInput = await ready("dialog[open] #vertex-credentials-file");
expect(sheetBtn("Service account file")?.getAttribute("aria-pressed") === "true" && closingSaInput.value === "",
  "service account should take precedence over Google sign-in with an empty path");
setInput(closingSaInput, demoSaPath);
sheetBtn("Done").click();
await waitForState(() => !query("dialog.studio-sheet"), "Vertex sheet closed after typing sa path");
expect(closingSaInput.value === "", "closing the sheet did not clear the service account path");
noLeak(demoSaPath);

// Existing Google sign-in model with no key or service account defaults to Google sign-in; closing clears typed key and path.
vertexState.configured = [];
openManage();
await ready("dialog[open] #vertex-project");
expect(sheetBtn("Google sign-in (runs out from time to time)")?.getAttribute("aria-pressed") === "true",
  "existing Google model should default to Google sign-in");
sheetBtn("API key").click();
const closingKeyInput = await ready("dialog[open] #vertex-api-key");
const closingKeyFile = query("dialog[open] #vertex-key-file");
setInput(closingKeyInput, demoKey);
setInput(closingKeyFile, demoKeyPath);
sheetBtn("Done").click();
await waitForState(() => !query("dialog.studio-sheet"), "Vertex sheet closed after typing key");
expect(closingKeyInput.value === "" && closingKeyFile.value === "",
  "closing the sheet did not clear the API key or path field");
noLeak(demoKey);
noLeak(demoKeyPath);
openManage();
await ready("dialog[open] #vertex-project");
sheetBtn("API key").click();
expect((await ready("dialog[open] #vertex-api-key")).value === "" &&
  query("dialog[open] #vertex-key-file").value === "", "typed key or path survived closing the sheet");
sheetBtn("Done").click();
await waitForState(() => !query("dialog.studio-sheet"), "Vertex sheet closed cleanly");

// With both a Google sign-in model and a key model, API key is chosen by default with saved placeholder.
vertexState.key_saved = true;
vertexState.saved.unshift({ id: "key_00000000000000000000000000000009", key: true, target: { project: "", location: "global", model: "gemini-4-neon", effort: "" } });
openManage();
const bothKeyInput = await ready("dialog[open] #vertex-api-key");
expect(sheetBtn("API key")?.getAttribute("aria-pressed") === "true" &&
  bothKeyInput.placeholder === "Saved. Leave empty to use it again.", "mixed models should default to API key with saved placeholder");
sheetBtn("Done").click();
await waitForState(() => !query("dialog.studio-sheet"), "Vertex sheet closed after mixed check");
// Only a chosen model changes a default, and only the one it was chosen for.
expect(query(".models-accounts").textContent.includes("Google Cloud and other APIs bill separately"), "no word about the cost");
await menuKit.open("models-default-chat");
query("#models-default-chat").click();
expect(!menuKit.menu("models-default-chat") && !menu.asked && !accountActions.length, "closing the menu changed an account or a default");
await menuKit.pick("models-default-chat", "Cloud Demo", "google");
await menuKit.until(() => menu.asked?.length, "the default was not saved");
expect(JSON.stringify(menu.asked) === JSON.stringify([{ action:"default", place:"chat", account:"google", model:lane.id, effort:"" }]) &&
  !writes.length, "wrong target for the default: " + JSON.stringify([menu.asked, writes]));
first = true;
location.hash = "#/models?tab=agents";
const picker = "#agent-default-omp-work", controls = "#omp-work-preference .models-agent-controls";
await ready(picker);
expect(query("#agent-default-omp").value === prior.id &&
  !query('#agent-default-omp option[value="vertex-demo"]'), "OMP Work preset offered as a regular account");
choose(picker, named.name);
query(controls + " button.btn:not([hidden])").click();
expect(query(picker).value === "" && !writes.length, "preset cancel wrote or changed the value");
choose(picker, named.name);
query(controls + " > button:last-child").click();
await waitForState(() => report.omp_work_preset === named.name && query(picker)?.value === named.name,
  "saved separate OMP Work preference");
expect(writes.length === 1 && query("#agent-default-omp").value === prior.id, "Work changed the Chat account");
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
profile = { harness: "eva", preset: "lane:desk-demo", model_connection: "", agent_model: "thinking:default" };
await launch();
await waitForState(() => query("#work-launch-thinking")?.value === "default", "the saved model's own level");
expect(menuKit.shown("work-launch-pick").endsWith(" · Model’s own"), "model's own level missing from the picker");
await leave();
profile = null;
await launch();
expect(query(preset)?.value === "lane:cloud-demo", "reviewed launcher ignored the first native model");
// A model on the owner's own server takes a level for this session. A hosted one shows none.
const thinking = "#work-launch-thinking";
expect(query(thinking).closest(".field").hidden, "offered a level for a hosted native model");
choose(preset, "lane:desk-demo");
await waitForState(() => !query(thinking).closest(".field").hidden && !query(submit).disabled, "levels of a local model");
expect(query(thinking).options[0].textContent === "Default (Medium)", "the launcher hides the level Eva asks for");
choose(thinking, "high");
query(submit).click();
await waitForState(() => creates.length === 2, "local model create");
expect(creates[1].preset === "lane:desk-demo" && creates[1].agent_model === "thinking:high", "the chosen level was not sent");
creates.pop();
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
expect(query("#agent-default-omp")?.value === prior.id && writes.length === 1,
  "ignored legacy OMP preset hid the actual shared account or wrote a new default");
