// A FreeHand Work default must not change the account used in Chat.
const signed = {id:"vp_"+"b".repeat(32),label:"Personal",agent:"freehand",ready:true,
  state:"ready",installed:true,preferred:true,chat_allowed:true};
const api = {id:"shared:studio", label:"Studio API", model:"example/small", ready:true,
  shared:true, provider:"Compatible", reasoning_effort:"max", chat_agents:["harness","omp","pi"]};
const route = { ...api, id:"studio", connection_id:api.id, kind:"shared_provider", can_set_default:true,
  compatible_harnesses:["eva","omp","pi","freehand"] };
const signIn = { ...signed, kind:"vendor_profile", is_default:true };
const defaults = {local:{}};
const preview = window.fetch;
const writes = [];
let profile = null;
const host = {harness:"freehand", source:"freehand_config", name:"former-host",
  label:"Host profile", ready:true, active:true, model:"host/model"};
level = "turbo";
Object.assign(report,{vendor_profiles:[signed],model_connections:[api],
  default_harnesses:{omp:{connection_id:"shared:gone",preset:"default"}}});
report.connection_support.freehand = { supported:true };
const {defaultChatAccount} = await import("/ui/model-connections.js");
const stale = defaultChatAccount(report,"omp");
expect(stale?.id === "shared:gone" && stale.ready === false, "missing API default silently cleared");
window.fetch = async (target, options = {}) => {
  const path = new URL(target, location.href).pathname;
  if (options.method === "PUT") {
    const body = JSON.parse(options.body);
    writes.push(path);
    expect(body.expected_preferred === signed.id, "different sign-in than reviewed");
    if (path === "/api/local/model-router/default") {
      expect(body.id === route.id && body.kind === route.kind, "wrong account for global default");
      signed.preferred = false;
      return json({ok:true});
    }
    expect(path === "/api/local/harness-defaults" && body.harness === "freehand" &&
      body.default_account_id === api.id, "wrong account for Work");
    defaults.local.freehand = body;
    report.default_harnesses.freehand = {connection_id:api.id,model_connection:api.id,preset:"default"};
  }
  if (path === "/api/local/model-router") return json({
    routes:signed.preferred ? [route,signIn] : [{...route,active:true}],
    active_default:signed.preferred ? signIn : route,
  });
  if (path === "/api/local/harness-defaults") return json({
    defaults, harnesses:[{id:"freehand",label:"FreeHand",available:true}],
  });
  const response = await preview(target,options);
  if (path === "/api/local/presets") {
    const data = await response.json();
    data.presets = data.presets.filter(p => p.harness !== "freehand").concat(host);
    return json(data);
  }
  if (path === workPath && options.method !== "POST") {
    const data = await response.json();
    if (data.projects) data.projects.find(p => p.id === "p_notes").last_profile = profile;
    return json(data);
  }
  return response;
};
const makeDefault = () => [...document.querySelectorAll(".model-account-actions button")].find(b => b.textContent === "Make default");
location.hash = "#/models";
await waitForState(makeDefault,"shared account action");
query("#models-add-provider-btn").click();
(await ready('#models-add-wizard [data-provider="openrouter"]')).click();
const apply = await ready("#wizard-provider-apply-all");
expect(!apply.checked && apply.closest("label").innerText.includes(signed.label), "wizard hid preferred sign-in change");
query("#models-add-wizard .wizard-foot .quiet").click();
location.hash = "#/models?tab=agents";
const picker = "#agent-default-freehand";
await waitForState(() => query(picker)?.textContent.includes("Work only"), "Work only account");
expect(!query(picker + ' option[value="former-host"]'), "unverifiable FreeHand preset in Models");
choose(picker,api.id);
query(picker).closest(".models-agent-controls").querySelector("button.btn").click();
const confirm = await ready("#agent-default-confirm");
expect(confirm.textContent.includes("Chat keeps " + signed.label), "unclear FreeHand override");
confirm.querySelector(".wizard-foot .primary").click();
await waitForState(() => writes.length && query(picker)?.value === api.id, "Work default");
expect(!defaultChatAccount(report,"freehand") && signed.preferred, "Chat inherited a Work-only API");
location.hash = "#/work";
(await ready('[data-work-launcher="p_notes"]')).click();
await waitForState(() => query("#work-launch-connection")?.value === api.id, "selected FreeHand API in Work");
const summary = query("#work-launch-connection-hint");
expect(summary.getClientRects().length && [api.label,api.model,"max"].every(word => summary.innerText.includes(word)),
  "missing model, account or effort in New Work");
expect(!query('#work-launch-preset option[value="former-host"]'), "unverifiable FreeHand preset in Work");
query('dialog[data-work-dialog="launcher"]').close();
location.hash = "#/today";
await waitForState(() => !query('[data-work-launcher="p_notes"]'), "left Work");
profile = {harness:"freehand", preset:host.name, model_connection:""};
location.hash = "#/work";
(await ready('[data-work-start="p_notes"]')).click();
const preset = await ready("#work-launch-preset");
await ready('[data-launcher-submit][aria-busy="false"]');
expect(preset.value === host.name && preset.selectedOptions[0].disabled &&
  query("[data-launcher-submit]").disabled && !query("#work-launch-connection").value,
  "old FreeHand preset silently replaced");
choose("#work-launch-preset","default");
expect(!query("[data-launcher-submit]").disabled && !query("#work-launch-connection").value,
  "explicit FreeHand default unavailable");
query('dialog[data-work-dialog="launcher"]').close();
location.hash = "#/models";
await waitForState(makeDefault,"shared model default");
makeDefault().click();
const global = await ready("#shared-default-confirm");
expect(global.innerText.includes(signed.label) && global.innerText.includes(api.label) &&
  global.scrollWidth <= global.clientWidth + 1, "wrong sign-in or overflow");
global.querySelector(".wizard-foot .quiet").click();
expect(writes.length === 1 && signed.preferred, "cancel replaced a sign-in");
makeDefault().click();
(await ready("#shared-default-confirm .wizard-foot .primary")).click();
await waitForState(() => !signed.preferred, "confirmed global replacement");
expect(writes.length === 2 && !chatSends && !creates.length && !accountActions.length, "extra request");
