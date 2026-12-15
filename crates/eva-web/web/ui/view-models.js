// Unified Models hub (#/models?tab=routing|agents|local):
// - Tab 1: Default model & unified routing (accounts + API/local routes), guided sign-in wizard, accounts.
// - Tab 2: Coding agents and defaults on the computer running Eva.
// - Tab 3: Local models & inference engine manager (install/update engine, start/stop server, download/remove models).

import { agentSetup, freeHandTools } from "./agent-setup.js";
import { openRouterPicker } from "./openrouter-models.js";
import { clear, el, formatSize } from "./dom.js";
import {
  chip,
  commandBox,
  customSelect,
  empty,
  kv,
  mark,
  notice,
  panel,
  skeleton,
  stepWizardDialog,
  tabBar,
} from "./components.js";
import {
  addModelRouterProvider,
  cancelLocalModelDownload,
  deleteLocalModel,
  downloadLocalModel,
  fetchHarnessDefaults,
  fetchLocalEngineJob,
  fetchLocalEngineStatus,
  fetchLocalMachines,
  fetchLocalModelDownloads,
  fetchLocalPresets,
  fetchLocalServers,
  fetchModelRouter,
  installHarnessBatteries,
  currentSessionRevision,
  installLocalEngine,
  relayOAuthCallback,
  saveHarnessDefault,
  saveOmpWorkPreset,
  setModelRouterDefault,
  startLocalServer,
  stopLocalServer,
} from "./api.js";
import { plainLaneKind } from "./view-settings.js";
import { addAgentProfile, agentProfiles } from "./agent-profiles.js";
import { addOpenRouterAccount, connectionAccounts, invalidKeyFile, openRouterKeyFile, refreshConnectionAccounts } from "./connection-accounts.js";

function fitLabel(fit) {
  switch (String(fit || "").toLowerCase()) {
    case "comfortable":
      return "Fits comfortably";
    case "tight":
      return "Tight fit";
    case "listed":
      return "Supported";
    case "no":
      return "Needs more memory";
    case "try":
      return "May run slowly";
    default:
      return "";
  }
}

function fitChipKind(fit) {
  switch (String(fit || "").toLowerCase()) {
    case "comfortable":
      return "ok";
    case "tight":
    case "try":
      return "warn";
    case "no":
      return "danger";
    default:
      return "";
  }
}

const BACKEND_ORDER = ["cuda", "vulkan", "metal", "cpu"];

function formatBackends(backends) {
  if (!Array.isArray(backends) || !backends.length) return "";
  const map = { cuda: "CUDA", vulkan: "Vulkan", metal: "Metal", cpu: "CPU" };
  return backends.map((b) => map[String(b).toLowerCase()] || b).join(", ");
}

function getContextWindow(entry) {
  if (!entry || !entry.settings) return null;
  const val = entry.settings.context ?? entry.settings.ctx;
  return typeof val === "number" && Number.isFinite(val) && val > 0 ? val : null;
}

function hardwareCapabilities(hwReport, recReport) {
  const hw = (hwReport && hwReport.hardware) || (recReport && recReport.hardware) || null;
  const os = String((hw && hw.os) || "").toLowerCase();
  const backend = String((hw && hw.backend) || "").toLowerCase();
  const gpuVendor = String((hw && hw.gpu_vendor) || "").toLowerCase();
  const gpus = Array.isArray(hw && hw.gpus) ? hw.gpus : [];
  const hasNvidia =
    gpuVendor === "nvidia" ||
    backend === "cuda" ||
    gpus.some((g) => String((g && g.vendor) || "").toLowerCase() === "nvidia");
  const isMac = os === "darwin" || os === "macos" || backend === "metal";
  return { hasInfo: Boolean(hw), isMac, hasNvidia, os };
}

function isBackendCompatible(backend, caps) {
  if (!caps.hasInfo) return true;
  const b = String(backend || "").toLowerCase();
  if (b === "metal") return caps.isMac;
  if (b === "cuda") return caps.hasNvidia;
  return true;
}

function sortBackends(set) {
  return Array.from(set).sort((a, b) => {
    const ia = BACKEND_ORDER.indexOf(a);
    const ib = BACKEND_ORDER.indexOf(b);
    return (ia === -1 ? 99 : ia) - (ib === -1 ? 99 : ib);
  });
}

function resolveFitForModel(group, recReport) {
  const rec = recReport && recReport.recommendation;
  if (!rec) return "";

  const candidates = [];
  if (rec.pick) candidates.push(rec.pick);
  if (Array.isArray(rec.alternatives)) candidates.push(...rec.alternatives);

  for (const item of candidates) {
    const matchById = item && item.id && group.ids.has(item.id);
    const matchByModel =
      item &&
      item.model &&
      group.model &&
      String(item.model).toLowerCase() === String(group.model).toLowerCase();
    if ((matchById || matchByModel) && item.sizing && item.sizing.fit) {
      return String(item.sizing.fit).toLowerCase();
    }
  }

  const usable = rec.budget && typeof rec.budget.usable_gib === "number" ? rec.budget.usable_gib : null;
  if (usable !== null && typeof group.min_memory_gib === "number" && group.min_memory_gib > 0) {
    if (group.min_memory_gib > usable) return "no";
    if (usable - group.min_memory_gib >= 2.0 || group.min_memory_gib <= usable * 0.85) {
      return "comfortable";
    }
    return "tight";
  }
  return "";
}

function groupAndFilterModels(rawModels, hwReport, recReport) {
  const caps = hardwareCapabilities(hwReport, recReport);
  const rec = recReport && recReport.recommendation;
  const recommendedId = rec && rec.pick && rec.pick.id ? rec.pick.id : "";
  const recommendedModel = rec && rec.pick && rec.pick.model ? String(rec.pick.model).toLowerCase() : "";

  const groups = new Map();

  for (const m of rawModels) {
    const rawBackends = Array.isArray(m.backends) ? m.backends.map((b) => String(b).toLowerCase()) : [];
    const compatible = rawBackends.length
      ? rawBackends.filter((b) => isBackendCompatible(b, caps))
      : [];
    if (rawBackends.length && !compatible.length) {
      continue;
    }

    const modelKey = String(m.model || m.label || m.id || "").trim().toLowerCase();
    const sizeKey = typeof m.total_bytes === "number" && m.total_bytes > 0 ? String(m.total_bytes) : "";
    const key = modelKey + "::" + sizeKey;

    let group = groups.get(key);
    if (!group) {
      group = {
        id: m.id,
        ids: new Set(),
        model: m.model || "",
        label: m.label || m.model || m.id || "Model",
        why: m.why || "",
        total_bytes: typeof m.total_bytes === "number" ? m.total_bytes : 0,
        min_memory_gib: typeof m.min_memory_gib === "number" ? m.min_memory_gib : 0,
        rank: typeof m.rank === "number" ? m.rank : 999,
        context: getContextWindow(m),
        backends: new Set(),
        installed: false,
        isPick: false,
      };
      groups.set(key, group);
    }

    if (m.id) group.ids.add(m.id);
    for (const b of compatible) group.backends.add(b);
    if (m.installed) group.installed = true;
    if (typeof m.rank === "number" && m.rank < group.rank) group.rank = m.rank;
    if (!group.why && m.why) group.why = m.why;
    if (!group.context) group.context = getContextWindow(m);
    if (
      (recommendedId && m.id === recommendedId) ||
      (recommendedModel && m.model && String(m.model).toLowerCase() === recommendedModel)
    ) {
      group.isPick = true;
    }
  }

  const list = Array.from(groups.values()).map((g) => ({
    ...g,
    backends: sortBackends(g.backends),
    fit: resolveFitForModel(g, recReport),
  }));

  list.sort((a, b) => {
    if (a.installed !== b.installed) return a.installed ? -1 : 1;
    if (a.isPick !== b.isPick) return a.isPick ? -1 : 1;
    if (a.rank !== b.rank) return a.rank - b.rank;
    return String(a.label).localeCompare(String(b.label));
  });

  return list;
}

// --- Live hub state & cleanup ---

let activePollTimer = 0;
let activeEngineJobId = "";
let modelsChangedHandler = null;
let modelsVisitToken = 0;
let modelsHubState = {
  router: null,
  routerError: "",
  defaultsData: null,
  presetsData: null,
  machinesData: null,
  selectedMachine: "local",
  engineStatus: null,
  serversData: null,
  downloads: {},
  localFilter: "all",
  busyAction: "",
  actionNotice: "",
  actionError: "",
  batteriesResult: null,
  batteriesError: "",
  lastEngineJob: null,
};

let activeProviderWizard = null;

export function stopModels() {
  activeProviderWizard?.close();
  modelsVisitToken += 1;
  if (activePollTimer) {
    clearTimeout(activePollTimer);
    activePollTimer = 0;
  }
  if (modelsChangedHandler && typeof window !== "undefined") {
    window.removeEventListener("eva:models-changed", modelsChangedHandler);
  }
  modelsChangedHandler = null;
  activeEngineJobId = "";
  modelsHubState.router = null;
  modelsHubState.defaultsData = null;
  modelsHubState.presetsData = null;
  modelsHubState.machinesData = null;
  modelsHubState.actionNotice = modelsHubState.actionError = "";
  modelsHubState.batteriesResult = null;
  modelsHubState.batteriesError = "";
  if (modelsHubState.busyAction === "batteries") modelsHubState.busyAction = "";
  modelsHubState.selectedMachine = "local";
}

function normalizeModelsTab(raw) {
  const t = String(raw || "").trim().toLowerCase();
  if (t === "agents" || t === "harnesses") return "agents";
  if (t === "local") return "local";
  return "routing";
}

function changeOrderLink(onOpenModelOrder) {
  const wrap = el(
    "p",
    { class: "who-answers-change" },
    el("a", {
      class: "link",
      href: "#/settings",
      id: "models-change-order",
      text: "Change Eva’s fallback order",
      on: {
        click: (ev) => {
          if (!onOpenModelOrder) return;
          ev.preventDefault();
          onOpenModelOrder();
        },
      },
    }),
  );
  wrap.dataset.level = "work";
  return wrap;
}

function vertexGuide() {
  const section = (title, ...content) => el("details", { class: "wizard-relay" },
    el("summary", { text: title }), ...content);
  return el("div", { class: "wizard-step-body", id: "vertex-guide" },
    el("h3", { text: "Gemini on Google Vertex AI" }),
    el("p", { text: "Use a Google Cloud project with billing and the Vertex AI API enabled. Google Cloud charges for model use." }),
    el("p", { text: "Use Application Default Credentials (ADC) for the user running Eva. If ADC is already set up, keep it." }),
    section("Set up Google Cloud sign-in",
      el("p", { text: "Run this in a terminal on the computer running Eva only if needed. It replaces that user’s previous ADC sign-in, which other apps may use." }),
      commandBox("gcloud auth application-default login"),
      el("p", { text: "A regular gcloud login is separate. Never paste credentials into Eva." })),
    section("Use with Eva Native",
      el("p", { text: "Already listed in Models? Choose Set as default there, or pick the model for one Work session." }),
      el("p", { text: "Otherwise, add a connection to eva.toml on the Eva host and restart Eva. Replace the example project and choose a supported model and location." }),
      notice("warn", "The first [[lanes]] entry replaces the older [models] list. Keep any existing models you need in the new list."),
      el("pre", { text: ['[[lanes]]', 'id = "vertex"', 'label = "Google Vertex AI"', 'kind = "vertex"',
        'enabled = true', 'project_id = "example-project"', 'location = "global"', 'model = "gemini-4-neon"'].join("\n") })),
    section("Use with OMP",
      el("p", { text: "Make GOOGLE_CLOUD_PROJECT and GOOGLE_CLOUD_LOCATION available to the process running Eva. In OMP, use /models to set the default role to a model such as google-vertex/gemini-4-neon." }),
      el("p", { text: "In Chat or Work, choose OMP and Agent default. To save a preset for Work, use /modelpreset save vertex in OMP, then choose it in Models → Agents & Defaults. OMP controls its models and sign-in." })),
  );
}

function confirmVertexDefault(route, apply) {
  activeProviderWizard?.close();
  const handle = stepWizardDialog({
    id: "vertex-confirm", title: "Use Google Vertex AI first?",
    onClose: () => { if (activeProviderWizard === handle) activeProviderWizard = null; },
    steps: [{
      title: "Review default", nextLabel: "Set as default",
      render: () => el("div", { class: "wizard-step-body" },
        el("p", { text: [route.label, route.model].filter(Boolean).join(" · ") }),
        el("p", { text: "This clears the shared default, agent defaults using that account and the preferred agent sign-in. Saved project choices and other agent defaults stay in place." }),
        el("p", { text: "Eva Native tries this model first in its model order. If it fails, another provider may receive the request. Google Cloud usage may cost money." })),
      onNext: ({ close }) => { close(); apply(); return false; },
    }],
  });
  activeProviderWizard = handle;
}

function openAddProviderWizard(refreshHost, { piSignIn, openRouterModels, providerPresets }) {
  activeProviderWizard?.close();
  let providerChoice = "openrouter";
  // First steps opens the picker before the account list has finished loading.
  const grokPreset = providerPresets?.xai ?? modelsHubState.router?.provider_presets?.xai;
  const providers = [
    { id: "codex", title: "ChatGPT with Codex", sub: "Existing sign-in or device code", kind: "cli" },
    ...(piSignIn ? [{ id: "pi", title: "ChatGPT with Pi", sub: "Device code · Chat only", kind: "cli" }] : []),
    { id: "claude", title: "Claude Code", sub: "Claude subscription", kind: "cli" },
    { id: "omp", title: "Oh-My-Pi (OMP)", sub: "Link an OMP profile", kind: "cli" },
    { id: "freehand", title: "FreeHand", sub: "macOS, Linux or WSL", kind: "cli" },
    { id: "openrouter", title: "OpenRouter API", sub: "Browser sign-in or API key", kind: "api" },
    { id: "openai_compat", title: "OpenAI-compatible server", sub: "Local server or HTTPS provider", kind: "api" },
    ...(grokPreset ? [{ id: "xai", title: "Grok API", sub: "Use an xAI API key", kind: "api" }] : []),
    { id: "vertex", title: "Google Vertex AI", sub: "Gemini setup guide", kind: "guide" },
    { id: "local_gguf", title: "Local model", sub: "Choose a download for this computer", kind: "local" },
  ];
  let wizardHandle = null;
  const chooserTitle = "Choose a provider";
  const stepTitle = (text) => {
    const dialog = wizardHandle?.dialog;
    if (!dialog?.open) return;
    dialog.querySelector(".wizard-foot #wizard-provider-save-btn")?.remove();
    const title = dialog.querySelector(".dialog-title");
    title.textContent = text;
    title.tabIndex = -1;
    title.focus({ preventScroll: true });
    dialog.querySelector(".dialog-body").scrollTop = 0;
  };

  wizardHandle = stepWizardDialog({
    id: "models-add-wizard",
    onClose: () => {
      if (activeProviderWizard === wizardHandle) activeProviderWizard = null;
    },
    title: chooserTitle,
    steps: [
      {
        title: "Choose provider",
        nextLabel: "Next",
        render: () => {
          stepTitle(chooserTitle);
          const group = el("div", { class: "provider-groups" });
          const entries = [
            ["API & local models", providers.filter(p => p.kind !== "cli")],
            ["Agent sign-ins", providers.filter(p => p.kind === "cli")],
          ];
          for (const [title, options] of entries) {
            const grid = el("div", { class: "wizard-provider-grid", attrs: { role: "group", "aria-label": title } });
            group.append(el("div", { class: "provider-group" }, el("h3", { text: title }), grid));
            for (const p of options) {
              const selected = providerChoice === p.id;
              grid.append(el("button", {
                type: "button", class: "choice-card" + (selected ? " is-selected" : ""),
                attrs: { "aria-pressed": String(selected), "data-provider": p.id, "aria-description": p.sub },
                on: { click: () => {
                  providerChoice = p.id;
                  for (const card of group.querySelectorAll("[data-provider]")) {
                    const active = card.dataset.provider === p.id;
                    card.classList.toggle("is-selected", active);
                    card.setAttribute("aria-pressed", String(active));
                  }
                } },
              }, el("span", { class: "choice-card-title", text: p.title }),
              el("span", { class: "choice-card-desc", text: p.sub })));
            }
          }
          return group;
        },
        onNext: async () => {
          const picked = providers.find((p) => p.id === providerChoice);
          if (picked && picked.kind === "local") {
            wizardHandle?.close();
            window.location.hash = "#/models?tab=local";
            return false;
          }
          return true;
        },
      },
      {
        title: "Connect",
        hideNext: true,
        render: () => {
          const picked = providers.find((p) => p.id === providerChoice) || providers[0];
          stepTitle(picked.title);
          if (picked.kind === "guide") return vertexGuide();
          const wrap = el("div", { class: "wizard-step-body" });
          if (picked.kind === "cli") {
            const guidance = {
              codex: "Use the Codex account on this computer or sign in with a device code. OMP and Pi need separate sign-ins.",
              pi: "Pi 1.10.0 on macOS or Linux uses a device code for Chat. For tools, choose a shared API account.",
              claude: "Link an existing Claude Code sign-in or create a separate profile for your subscription.",
              omp: "Link an existing profile or create one on this computer. Each OMP profile supports one signed-in account.",
              freehand: "Run Eva and FreeHand together on macOS, Linux or in WSL. FreeHand can run commands without asking.",
            };
            const progress = el("p", { class: "muted", attrs: { role: "status" } });
            wrap.append(
              el("p", { text: guidance[picked.id] }),
              el("div", { class: "actions" }, el("button", {
                id: "wizard-open-profile", type: "button", class: "btn primary",
                text: "Choose sign-in",
                on: { click: () => {
                  if (addAgentProfile(picked.id)) wizardHandle?.close();
                  else progress.textContent = "Agent profiles aren’t ready. Check the connection to Eva and try again.";
                } },
              })),
              progress,
            );
            if (picked.id !== "omp") return wrap;
            let relayBusy = false;
            let relayMsg = "";
            let relayErr = "";
            const relayStatus = el("div", { class: "wizard-relay-status" });
            const relayInput = el("input", {
              type: "password",
              id: "wizard-oauth-relay-url",
              placeholder: "Local redirect link",
              attrs: { "aria-label": "OAuth redirect callback URL", autocomplete: "off", spellcheck: "false" },
            });
            const paintRelayStatus = () => {
              clear(relayStatus);
              if (relayErr) relayStatus.append(notice("danger", relayErr));
              else if (relayMsg) relayStatus.append(notice("ok", relayMsg));
            };
            const relayBtn = el("button", {
              type: "button",
              class: "btn sm",
              id: "wizard-oauth-relay-btn",
              text: "Deliver callback link",
              on: {
                click: async () => {
                  const relayUrl = relayInput.value.trim();
                  if (relayBusy || !relayUrl) return;
                  relayInput.value = "";
                  relayBusy = true;
                  relayErr = "";
                  relayMsg = "";
                  relayBtn.disabled = true;
                  relayBtn.textContent = "Delivering…";
                  paintRelayStatus();
                  try {
                    await relayOAuthCallback(relayUrl);
                    relayMsg = "Link delivered. Check OMP to confirm sign-in.";
                  } catch {
                    relayErr = "Could not deliver the link. Start a new sign-in on this computer and try again.";
                  } finally {
                    relayBusy = false;
                    relayBtn.disabled = false;
                    relayBtn.textContent = "Deliver callback link";
                    paintRelayStatus();
                  }
                },
              },
            });

            wrap.append(el("details", { class: "wizard-relay" },
              el("summary", { text: "Using OMP over SSH?" }),
              el("p", { class: "muted", text: "Run omp login on the computer running Eva. If the browser can’t finish sign-in there, deliver the final localhost redirect here." }),
              el("a", { class: "btn sm", href: "#/terminal", text: "Open terminal",
                on: { click: () => wizardHandle?.close() } }),
              el("div", { class: "field" },
                el("label", { attrs: { for: "wizard-oauth-relay-url" }, text: "Redirect link from this sign-in" }),
                el("div", { class: "proj-inline" }, relayInput, relayBtn),
              ),
              relayStatus,
            ));
          } else {
            const grok = picked.id === "xai";
            const compatible = picked.id === "openai_compat";
            let labelVal = grok ? "Grok" : compatible ? "OpenAI-compatible server" : "OpenRouter";
            let modelVal = grok ? grokPreset.model : compatible ? "" : "openrouter/free";
            let effortVal = "auto";
            let baseUrlVal = "";
            let keyless = false;
            const preferred = modelsHubState.router?.active_default?.kind === "vendor_profile"
              ? modelsHubState.router.active_default : null;
            let setDefVal = !preferred;
            let keyEntry = picked.id !== "openrouter";
            let busy = false;
            let errText = "";
            let okText = "";
            const pane = el("div", { class: "wizard-step-body" });
            const renderPane = () => {
              clear(pane);
              const footer = wizardHandle.dialog.querySelector(".wizard-foot");
              footer.querySelector("#wizard-provider-save-btn")?.remove();
              if (okText) {
                pane.append(notice("ok", okText), el("p", {
                  text: setDefVal ? "Selected for new sessions with compatible agents. Send a message to test it."
                    : "Choose it from the account menu when starting a chat or session.",
                }), el("div", { class: "actions" },
                  el("a", { class: "btn primary", href: "#/first-steps", text: "Continue setup", on: { click: () => wizardHandle?.close() } }),
                  el("button", { class: "btn", type: "button", text: "Done", on: { click: () => wizardHandle?.close() } })));
                if (pane.isConnected) footer.hidden = true;
                pane.querySelector("a").focus();
                return;
              }
              if (errText) pane.append(notice("danger", errText));
              const form = el("form", {
                class: "wizard-account-form", id: "wizard-account-form", attrs: { autocomplete: "off" },
                on: { submit: async (event) => {
                  event.preventDefault();
                  if (busy || okText || !form.isConnected) return;
                  if (catalog && !catalog.parse()) {
                    modelInput.reportValidity();
                    return;
                  }
                  if (file && !credentials.open) {
                    form.querySelector("#wizard-provider-sign-in").click();
                    return;
                  }
                  const importing = file?.selected();
                  const missing = !labelVal.trim() ? "label" : compatible && !baseUrlVal.trim() ? "url" :
                    !modelVal.trim() ? "model" : !keyless && !importing && !keyInput.value.trim() ? "key" : "";
                  if (missing) {
                    const input = form.querySelector("#wizard-provider-" + missing);
                    input.setCustomValidity(missing === "key" ? "Enter an API key." : "Fill in this field.");
                    input.reportValidity();
                    // A key file or the local option can replace typing in this field.
                    input.setCustomValidity("");
                    return;
                  }
                  busy = true;
                  errText = "";
                  okText = "";
                  form.inert = true;
                  const key = importing ? await file.take() : keyInput.value.trim();
                  keyInput.value = "";
                  if (!form.isConnected) {
                    busy = false;
                    return;
                  }
                  if (importing && !key) {
                    busy = false;
                    errText = invalidKeyFile;
                    renderPane();
                    return;
                  }
                  renderPane();
                  try {
                    const saved = await addModelRouterProvider({
                      label: labelVal.trim(),
                      provider: picked.id,
                      base_url: baseUrlVal.trim(),
                      api_key: keyless ? "" : key,
                      keyless,
                      model: modelVal.trim(),
                      reasoning_effort: effortVal,
                      set_default: setDefVal,
                      apply_to_all_agents: setDefVal,
                    });
                    if (!pane.isConnected) return;
                    await refreshConnectionAccounts();
                    okText = "Saved " + (saved?.label || labelVal) + " (" + (saved?.model || modelVal) + ").";
                    if (refreshHost && pane.isConnected) refreshHost(true);
                  } catch (err) {
                    errText = err?.status === 409
                      ? "Check the account name and vault, then try again."
                      : "Could not save this provider. Check the name, key, model and server URL.";
                  } finally {
                    busy = false;
                    if (pane.isConnected) renderPane();
                  }
                } },
              });
              form.inert = busy;
              form.setAttribute("aria-busy", String(busy));
              pane.append(form);
              const keyInput = el("input", {
                type: "password",
                id: "wizard-provider-key",
                placeholder: picked.id === "openrouter" ? "sk-or-v1-..." : "API key or token",
                attrs: { autocomplete: "off", spellcheck: "false", autocapitalize: "none", autocorrect: "off" },
              });
              const file = picked.id === "openrouter" ? openRouterKeyFile(keyInput, "wizard-provider-key-file") : null;
              const effortSel = customSelect({
                id: "wizard-provider-effort",
                ariaLabel: "Reasoning effort",
                compact: true,
                value: effortVal,
                options: [
                  { value: "auto", label: "Auto" },
                  { value: "low", label: "Low" },
                  { value: "medium", label: "Medium" },
                  { value: "high", label: "High" },
                  { value: "xhigh", label: "XHigh" },
                  ...(!grok ? [{ value: "max", label: "Max" }] : []),
                ],
                onChange: (v) => { effortVal = v; },
              });

              const modelInput = el("input", {
                type: "text", id: "wizard-provider-model", value: modelVal, required: true,
                attrs: { spellcheck: "false", autocapitalize: "none", autocorrect: "off" },
                placeholder: picked.id === "openrouter" ? "provider/model or OpenRouter link" : "Server model ID",
                on: { input: ev => { modelVal = ev.target.value; } },
              });
              const catalog = picked.id === "openrouter" ? openRouterPicker({
                input: modelInput, browse: openRouterModels,
                select: (model, effort) => {
                  modelVal = model;
                  if (effort) { effortSel.setValue(effort); effortVal = effort; }
                },
              }) : null;
              // Keep Save in reach on a phone. OpenRouter has two methods,
              // so its key action belongs inside the optional key fields.
              const submit = el("button", {
                type: "submit", class: "btn primary", id: "wizard-provider-save-btn",
                attrs: { form: form.id }, disabled: busy, text: busy ? "Saving…" : "Save & connect",
              });
              if (!file) footer.querySelector(".wizard-foot-actions").append(submit);
              const keyFields = el("div", { class: "wizard-key-fields" },
                keyless ? null : el("div", { class: "field" },
                  el("label", { attrs: { for: "wizard-provider-key" }, text: "API key" }),
                  keyInput,
                ),
                file?.control,
                file ? el("div", { class: "actions" }, submit) : null,
              );
              const credentials = !file ? keyFields : el("details", {
                id: "wizard-key-entry", class: "wizard-key-entry", attrs: keyEntry ? { open: "" } : {},
                on: { toggle: (ev) => {
                  if (!ev.currentTarget.isConnected) return;
                  keyEntry = ev.currentTarget.open;
                  const signIn = form.querySelector("#wizard-provider-sign-in");
                  signIn?.classList.toggle("primary", !keyEntry);
                  if (!keyEntry) {
                    keyInput.value = "";
                    file.clear();
                  }
                } },
              }, el("summary", { text: "Use an API key or .txt file" }), keyFields);
              form.append(el("div", { class: "wizard-model-fields" },
                el("div", { class: "field" },
                  el("label", { attrs: { for: "wizard-provider-label" }, text: "Display name" }),
                  el("input", {
                    type: "text",
                    id: "wizard-provider-label",
                    required: true,
                    value: labelVal,
                    placeholder: "e.g. Studio",
                    on: { input: (ev) => { labelVal = ev.target.value; } },
                  }),
                ),
                compatible ? el("div", { class: "field" },
                  el("label", { attrs: { for: "wizard-provider-url" }, text: "Base URL" }),
                  el("input", {
                    type: "url", id: "wizard-provider-url", required: true,
                    value: baseUrlVal, placeholder: "Server URL ending in /v1",
                    on: { input: (ev) => { baseUrlVal = ev.target.value; } },
                  }),
                ) : null,
                compatible
                  ? el("label", { class: "memory-toggle-row" },
                      el("input", {
                        type: "checkbox",
                        id: "wizard-provider-keyless",
                        checked: keyless,
                        on: { change: (ev) => {
                          keyless = Boolean(ev.target.checked);
                          keyInput.value = "";
                          errText = "";
                          renderPane();
                          pane.querySelector("#wizard-provider-keyless").focus({ preventScroll: true });
                        } },
                      }),
                      el("span", { class: "memory-toggle-copy" },
                        el("span", { class: "memory-toggle-title", text: "My local server needs no API key" }),
                        el("span", { class: "memory-toggle-desc", text: "Only localhost, 127.0.0.1 or [::1] on Eva’s computer." }),
                      ),
                    )
                  : null,
                el("div", { class: "field" },
                  el("label", { attrs: { for: "wizard-provider-model" }, text: catalog ? "Model ID or page link" : "Model ID" }),
                  modelInput,
                ),
                el("div", { class: "field" },
                  el("label", { attrs: { for: "wizard-provider-effort" }, text: "Reasoning effort" }),
                  effortSel,
                ),
                catalog?.control,
              ));
              if (!file && !keyless) form.append(credentials);
              form.append(
                el("label", { class: "memory-toggle-row" },
                  el("input", {
                    type: "checkbox",
                    id: "wizard-provider-apply-all",
                    checked: setDefVal,
                    on: { change: (ev) => { setDefVal = Boolean(ev.target.checked); } },
                  }),
                  el("span", { class: "memory-toggle-copy" },
                    el("span", { class: "memory-toggle-title", text: "Use by default with compatible agents" }),
                    el("span", { class: "memory-toggle-desc", text: "Eva Native and OMP, plus Pi Chat and supported FreeHand Work sessions." }),
                    preferred ? el("span", { class: "memory-toggle-desc", text: "Turning this on replaces " + preferred.label + " as your preferred sign-in. It stays saved." }) : null,
                  ),
                ),
                el("p", { class: "hint", text: keyless
                  ? "Your local server receives prompts and tool results."
                  : "Your provider receives prompts and tool results. Usage may cost money." }),
              );
              if (grok) form.append(el("p", { class: "hint", id: "wizard-provider-target" },
                "Use an xAI API key for ", el("code", { text: grokPreset.base_url }), ". Grok subscriptions are separate."));
              if (picked.id === "openrouter") form.append(el("div", { class: "actions wizard-login" },
                  el("button", {
                    id: "wizard-provider-sign-in", class: file && !keyEntry ? "btn primary" : "btn", type: "button",
                    text: openRouterModels ? "Sign in with OpenRouter" : "Sign in for OpenRouter Free",
                    on: { click: () => {
                      if (busy || !form.isConnected) return;
                      if (!catalog?.parse()) { modelInput.reportValidity(); return; }
                      const label = form.querySelector("#wizard-provider-label");
                      if (!label.reportValidity() || !label.value.trim()) return label.focus();
                      const choice = openRouterModels ? {
                        model: modelVal.trim(), reasoning_effort: effortVal, set_default: setDefVal,
                      } : null;
                      if (addOpenRouterAccount(labelVal.trim(), choice)) {
                        keyInput.value = "";
                        file.clear();
                        wizardHandle?.close();
                      } else {
                        errText = "OpenRouter sign-in is unavailable. Try again or use a key.";
                        renderPane();
                      }
                    } },
                  }),
                  el("span", { class: "hint", text: openRouterModels
                    ? "Continue in your browser or paste a one-time code."
                    : "Choose the API key option for a specific model." }),
              ));
              if (file) form.append(credentials);
            };

            renderPane();
            wrap.append(pane);
          }
          return wrap;
        },
      },
    ],
  });
  activeProviderWizard = wizardHandle;
}

function buildDefaultRouterPanel(lanesData, lanesUnavailable, onRefresh) {
  const p = panel("Eva Native");
  p.el.dataset.level = "chat";
  p.el.id = "models-who-answers";

  const router = modelsHubState.router;
  if (router && (Array.isArray(router.routes) || router.active_default)) {
    // Managed connections already have their own row and actions.
    const routesList = (Array.isArray(router.routes) ? router.routes : [])
      .filter(r => r.kind === "lane" && !r.connection_id);
    if (!routesList.length) {
      p.el.hidden = true;
      return p.el;
    }
    const list = el("div", { class: "rows models-router-list" });
    for (const r of routesList) {
      const vertex = r.provider === "Google Vertex";
      const isDef = router.active_default
        ? router.active_default.kind === r.kind && router.active_default.id === r.id
        : Boolean(r.active || r.preferred);
      const off = r.enabled === false;
      const signedIn = r.ready || r.reachable;
      const statusChip = off ? chip("Off") : signedIn ? chip(vertex ? "ADC available" : "Ready", "ok") : chip("Needs check", "warn");
      const first = vertex && r.is_first && (!router.active_default || router.active_default.kind === "lane");
      const applyDefault = async () => {
        modelsHubState.busyAction = "default:" + r.id;
        modelsHubState.actionError = "";
        if (onRefresh) onRefresh(false);
        try {
          await setModelRouterDefault({ kind: r.kind, id: r.id });
          if (router.active_default?.kind === "vendor_profile") await refreshConnectionAccounts();
          const label = r.label || r.id;
          modelsHubState.actionNotice = vertex
            ? label + " is first in Eva Native’s model order."
            : "Default updated to " + label + ".";
        } catch (err) {
          modelsHubState.actionError = (err && err.message) || "Could not update default.";
        } finally {
          modelsHubState.busyAction = "";
          if (onRefresh) onRefresh(true);
        }
      };
      const setBtn = !isDef && !first
        ? off || r.can_set_default === false ? null : el("button", {
            type: "button",
            class: "btn sm",
            disabled: modelsHubState.busyAction === "default:" + r.id,
            text: modelsHubState.busyAction === "default:" + r.id ? "Saving…" : "Set as default",
            on: { click: () => vertex ? confirmVertexDefault(r, applyDefault) : applyDefault() },
          })
        : chip(first ? "First choice" : "Default", "ok");
      const shownModel = r.model_display || r.model || "";
      const detail = vertex ? off ? "Disabled." : signedIn
        ? "Google sign-in available. Model access has not been tested."
        : "Check Google Cloud sign-in and project settings on the Eva host." : r.detail;
      list.append(
        el(
          "div",
          { class: "row" + (isDef || first ? " is-default" : "") },
          mark(!off && (r.ready || r.reachable) ? "ok" : "idle"),
          el(
            "div",
            { class: "row-main" },
            el(
              "div",
              { class: "rec-pick-head" },
              el("span", { class: "row-title", text: r.label || r.id }),
            ),
            el("span", {
              class: "row-meta",
              text: [shownModel && shownModel !== r.label ? "Model: " + shownModel : "", r.agent ? "Agent: " + r.agent : "", detail || ""]
                .filter(Boolean)
                .join(" · "),
            }),
          ),
          el("div", { class: "row-end" }, statusChip, setBtn),
        ),
      );
    }
    p.body.append(list);
    return p.el;
  }

  if (lanesUnavailable) {
    p.body.append(empty("Model status is not available on this server"));
    return p.el;
  }

  if (!lanesData) {
    p.body.append(skeleton(2, "active model"));
    return p.el;
  }

  const list = Array.isArray(lanesData.lanes)
    ? lanesData.lanes
    : Array.isArray(lanesData)
      ? lanesData
      : [];
  const active = list.find((item) => item && item.enabled !== false && item.reachable === true) || null;

  if (active) {
    const metaParts = [plainLaneKind(active.kind)];
    if (active.host) metaParts.push(active.host);
    p.body.append(
      el(
        "div",
        { class: "rows" },
        el(
          "div",
          { class: "row" },
          mark("ok"),
          el(
            "div",
            { class: "row-main" },
            el("span", { class: "row-title", text: active.label || active.id || "Model" }),
            el("span", { class: "row-meta", text: metaParts.join(" · ") }),
          ),
          el("div", { class: "row-end" }, chip("Active default", "ok")),
        ),
      ),
    );
  } else {
    p.body.append(
      el(
        "div",
        { class: "rows" },
        el(
          "div",
          { class: "row" },
          mark("idle"),
          el(
            "div",
            { class: "row-main" },
            el("span", { class: "row-title", text: "No default model ready right now" }),
            el("span", {
              class: "row-meta",
              text: "Sign in to an account, add an API key, or start a local model server.",
            }),
          ),
          el("div", { class: "row-end" }, chip("Not ready", "warn")),
        ),
      ),
    );
  }

  return p.el;
}

function buildCompactLocalSummaryCard(recReport) {
  const pick = recReport?.recommendation?.pick;
  const name = pick?.label || pick?.model || pick?.id;
  return el("a", { class: "models-local-link", href: "#/models?tab=local" },
    el("span", { text: name ? "Suggested for this computer" : "Manage local models" }),
    el("strong", {}, name || "", el("span", { attrs: { "aria-hidden": "true" }, text: " →" })));
}

function buildRecommendationPanel(recReport, { onDownloadAndServe } = {}) {
  const p = panel("Suggested for this computer");
  p.el.dataset.level = "chat";
  const rec = recReport && recReport.recommendation;
  if (!rec) {
    p.body.append(empty("No recommendation available yet"));
    return p.el;
  }

  const pick = rec.pick;
  const wrap = el("div", { class: "rec-card" });

  if (pick) {
    const fit = pick.sizing && pick.sizing.fit ? fitLabel(pick.sizing.fit) : "";
    wrap.append(
      el(
        "div",
        { class: "rec-pick-head" },
        el("span", { class: "rec-pick-name", text: pick.label || pick.model || pick.id }),
        fit ? chip(fit, fitChipKind(pick.sizing.fit)) : null,
      ),
    );
  } else {
    wrap.append(el("p", { class: "rec-pick-name", text: "No local model fits automatically" }));
  }

  if (rec.reason) {
    wrap.append(el("p", { class: "rec-reason", text: rec.reason }));
  }

  const budget = rec.budget;
  const pairs = [];
  if (pick && pick.sizing && typeof pick.sizing.need_gib === "number") {
    pairs.push(["Estimated memory", pick.sizing.need_gib.toFixed(1) + " GiB"]);
  }
  if (budget && typeof budget.usable_gib === "number") {
    const total = typeof budget.total_gib === "number" ? " of " + budget.total_gib.toFixed(1) + " GiB" : "";
    pairs.push(["Usable memory", budget.usable_gib.toFixed(1) + " GiB" + total]);
  }
  const pickCtx = getContextWindow(pick);
  if (pickCtx) {
    pairs.push(["Context window", pickCtx.toLocaleString() + " tokens"]);
  }
  if (pairs.length) {
    wrap.append(kv(pairs));
  }

  if (Array.isArray(rec.warnings) && rec.warnings.length) {
    for (const w of rec.warnings) {
      wrap.append(notice("warn", w));
    }
  }

  if (pick && pick.id && onDownloadAndServe) {
    wrap.append(
      el(
        "div",
        { class: "actions" },
        el("button", {
          type: "button",
          class: "btn sm primary",
          disabled: Boolean(modelsHubState.busyAction),
          text: "Download & start server",
          on: { click: () => onDownloadAndServe(pick.id) },
        }),
      ),
    );
  }

  p.body.append(wrap);
  return p.el;
}

function ompWorkPreference(current, presets, onRefresh) {
  const named = presets.filter(p => p.harness === "omp" && p.source === "omp_config" && p.name &&
    p.name.toLowerCase() !== "default");
  if (!named.length && !current) return null;
  const options = [{ value: "", label: "Follow OMP account default" }];
  for (const p of named) {
    if (options.some(o => o.value === p.name)) continue;
    const disabled = !p.ready || named.filter(other => other.name === p.name).length !== 1 ||
      !/^[\p{L}\p{N}][\p{L}\p{N}._ -]*$/u.test(p.name) || p.name !== p.name.trim() || p.name.length > 96;
    const label = [p.name, p.model].filter(Boolean).join(" · ");
    options.push({ value: p.name, label: label + (disabled ? " (unavailable)" : ""), disabled });
  }
  if (!options.some(o => o.value === current)) {
    options.push({ value: current, label: current + " (unavailable)", disabled: true });
  }
  const picker = customSelect({
    id: "agent-default-omp-work", ariaLabel: "OMP preset for new Work projects", compact: true,
    value: current, options,
    onChange: value => {
      save.disabled = value === current || !options.some(o => o.value === value && !o.disabled);
      cancel.hidden = value === current;
    },
  });
  const cancel = el("button", { type: "button", class: "btn sm", text: "Cancel", hidden: true,
    on: { click: () => { picker.setValue(current); save.disabled = true; cancel.hidden = true; } },
  });
  const save = el("button", { type: "button", class: "btn sm", text: "Save", disabled: true,
    on: { click: async () => {
      const preset = picker.getValue();
      save.disabled = true;
      cancel.hidden = true;
      modelsHubState.actionError = "";
      try {
        await saveOmpWorkPreset(current, preset);
        modelsHubState.actionNotice = preset ? "Saved an OMP preset for new Work projects." : "Work now follows the OMP account default.";
      } catch (err) {
        modelsHubState.actionError = err?.message || "Could not save the OMP Work preset.";
      } finally {
        onRefresh(true);
      }
    } },
  });
  return el("div", { class: "row models-agent-row", id: "omp-work-preference" },
    el("div", { class: "row-main" },
      el("span", { class: "row-title", text: "OMP preset for Work" }),
      el("span", { class: "row-meta", text: "A preset overrides the OMP account default for new Work projects and uses OMP’s own sign-in. Chat and saved projects stay unchanged." })),
    el("div", { class: "row-end models-agent-controls" }, picker, cancel, save));
}

function confirmApiDefault(agent, current, api, apply, cancel) {
  activeProviderWizard?.close();
  let confirmed = false;
  const handle = stepWizardDialog({
    id: "agent-default-confirm", title: agent.id === "freehand" ? "Use this account in FreeHand Work?"
      : "Replace the " + agent.label + " default?",
    onClose: () => {
      if (activeProviderWizard === handle) activeProviderWizard = null;
      if (!confirmed) cancel();
    },
    steps: [{
      title: "Review account", nextLabel: "Use " + api.label,
      render: () => el("div", { class: "wizard-step-body" },
        el("p", { text: agent.id === "freehand"
          ? api.label + " will be the default for new FreeHand Work projects. Chat keeps " + current.label + "."
          : api.label + " will replace " + current.label + " as the default for " + agent.label + ". The sign-in stays saved." }),
        el("p", { text: "Existing chats, saved project choices and other agents keep their settings. API usage may cost money." })),
      onNext: ({ close }) => { confirmed = true; close(); apply(); return false; },
    }],
  });
  activeProviderWizard = handle;
}

function buildAgentsDefaultsTab(onRefresh) {
  const frag = document.createDocumentFragment();
  const data = modelsHubState.defaultsData;
  const machinesList = [
    { id: "local", label: "This computer" },
    ...((modelsHubState.machinesData?.machines || data?.machines || []).filter(m =>
      m.id !== "local" && m.kind !== "local" && (m.label || m.name || m.id) !== "local").map((m) => ({
      id: m.label || m.name || m.id,
      label: m.label || m.name || m.id,
      reachable: m.reachable,
    }))),
  ];

  const machinePills = el("div", { class: "models-machine-pills" });
  for (const m of machinesList) {
    const active = modelsHubState.selectedMachine === m.id;
    machinePills.append(
      el("button", {
        type: "button",
        class: "focus-filter",
        text: m.label,
        attrs: { "aria-pressed": active ? "true" : "false" },
        on: {
          click: () => {
            modelsHubState.selectedMachine = m.id;
            onRefresh(false);
          },
        },
      }),
    );
  }

  const p = panel("Agent defaults", { id: "models-agent-defaults" });
  p.body.append(
    el("p", {
      class: "model-account-intro",
      text: "Choose an account for new sessions. Saved chats and project choices stay in place.",
    }),
  );
  if (machinesList.length > 1) p.body.append(machinePills);

  const machine = modelsHubState.selectedMachine;
  const savedForMachine = data?.defaults?.[machine] || {};
  if (machine !== "local") {
    p.body.append(el("p", { id: "paired-agent-defaults", text:
      "Open Models on " + machine + " to choose its agents and accounts. SSH pairing does not share these settings." }));
    if (Object.keys(savedForMachine).length) {
      p.body.append(el("p", { class: "hint",
        text: "Older choices for " + machine + " are kept here as a local record. They do not change its settings." }));
    }
    return p.el;
  }
  const routes = Array.isArray(modelsHubState.router?.routes) ? modelsHubState.router.routes : [];
  const discoveredPresets = Array.isArray(modelsHubState.presetsData?.presets)
    ? modelsHubState.presetsData.presets
    : [];

  const choicesForAgent = (agentId) => {
    const out = [{ value: "", label: agentId === "pi" ? "Choose an account in Chat" : "Agent built-in default" }];
    const seen = new Set([""]);
    for (const r of routes) {
      if (Array.isArray(r.compatible_harnesses) && !r.compatible_harnesses.includes(agentId)) {
        continue;
      }
      if (r.kind === "vendor_profile" || r.ready === false || r.enabled === false) continue;
      if (agentId === "pi" && !r.connection_id) continue;
      if (!r.connection_id && !(agentId === "eva" && r.kind === "lane" && r.native_default !== false)) continue;
      const val = r.connection_id || "lane:" + r.id;
      if (!val || val === "Agent default" || seen.has(val)) continue;
      seen.add(val);
      out.push({
        value: val,
        label: [r.label, r.raw_model || r.model, agentId === "freehand" && r.connection_id ? "Work only" : ""].filter(Boolean).join(" · "),
      });
    }
    return out;
  };

  const agentDefs = Array.isArray(data?.harnesses) && data.harnesses.length
    ? data.harnesses
    : [
        { id: "codex", label: "Codex" },
        { id: "claude", label: "Claude Code" },
        { id: "omp", label: "Oh-My-Pi (OMP)" },
        { id: "freehand", label: "FreeHand" },
        { id: "eva", label: "Eva Native" },
        { id: "agy", label: "Antigravity" },
        { id: "pi", label: "Pi CLI" },
      ];

  const rows = el("div", { class: "rows" });
  for (const row of agentDefs) {
    const agent = row.id === "harness" ? { ...row, id: "eva" } : row;
    const cur = savedForMachine[agent.id] || {};
    const preferred = routes.find(r =>
      r.kind === "vendor_profile" && r.agent === agent.id && (r.is_default || r.active));
    if (!["eva", "omp", "pi", "freehand"].includes(agent.id)) {
      const named = agent.id === "codex" || agent.id === "claude";
      rows.append(el("div", { class: "row models-agent-row" },
        mark(agent.available === false ? "idle" : "ok"),
        el("div", { class: "row-main" },
          el("span", { class: "row-title", text: agent.label || agent.id }),
          el("span", { class: "row-meta", text: preferred ? preferred.label + " · Preferred sign-in" :
            "Uses the agent’s own settings." })),
        named ? el("a", { class: "link", href: "#/models?tab=routing", text: "Agent sign-ins" }) : null));
      continue;
    }
    const oldPreset = agent.id === "omp" && !cur.default_account_id && cur.default_preset && cur.default_preset !== "default";
    const inherited = (!cur.default_preset || oldPreset) && !cur.default_account_id &&
      modelsHubState.presetsData?.default_harnesses?.[agent.id]?.connection_id;
    let draftModel = cur.default_account_id || inherited ||
      (!oldPreset && (cur.default_preset?.startsWith("lane:") ? cur.default_preset : cur.default_model)) || "";
    if (agent.id === "freehand" && !cur.default_account_id && cur.default_preset && cur.default_preset !== "default") {
      draftModel = cur.default_preset;
    }
    const modelChoices = choicesForAgent(agent.id);
    if (preferred && agent.id === "freehand") {
      modelChoices[0] = { value: "", label: preferred.label + " · Preferred sign-in", disabled: !draftModel };
    } else if (preferred) {
      draftModel = preferred.id;
      modelChoices[0] = { value: preferred.id, label: preferred.label + " · Preferred sign-in", disabled: true };
    }
    if (!modelChoices.some(c => c.value === draftModel)) {
      modelChoices.push({ value: draftModel, label: "Unavailable choice", disabled: true });
    }
    const initial = draftModel;
    const canSave = () => draftModel !== initial && modelsHubState.busyAction !== "save:" + agent.id &&
      modelChoices.some(c => c.value === draftModel && !c.disabled);
    const modelSel = customSelect({
      id: "agent-default-" + agent.id,
      ariaLabel: "Default model for " + agent.label,
      compact: true,
      value: draftModel,
      options: modelChoices,
      onChange: (v) => {
        draftModel = v;
        saveBtn.disabled = !canSave();
      },
    });
    const save = async (api) => {
      modelsHubState.busyAction = "save:" + agent.id;
      modelsHubState.actionError = "";
      onRefresh(false);
      try {
        const res = await saveHarnessDefault({
          machine, harness: agent.id,
          default_model: api ? api.preset_id || api.model : draftModel,
          default_preset: api ? agent.id === "eva" ? "lane:" + api.id : "default" : draftModel || "default",
          default_account_id: api?.connection_id || "",
          ...(preferred && api ? { expected_preferred: preferred.id } : {}),
        });
        modelsHubState.defaultsData = { ...modelsHubState.defaultsData, ...res };
        modelsHubState.actionNotice = "Saved default for " + agent.label + " on this computer.";
      } catch (err) {
        modelsHubState.actionError = (err && err.message) || "Could not save agent default.";
      } finally {
        modelsHubState.busyAction = "";
        onRefresh(Boolean(api));
      }
    };
    const saveBtn = el("button", {
      type: "button",
      class: "btn sm",
      disabled: !canSave(),
      text: modelsHubState.busyAction === "save:" + agent.id ? "Saving…" : "Save",
      on: {
        click: () => {
          if (!canSave()) return;
          const api = routes.find(r => r.connection_id && r.connection_id === draftModel);
          if (preferred && api) {
            confirmApiDefault(agent, preferred, api, () => save(api), () => onRefresh(false));
          } else {
            save(api);
          }
        },
      },
    });

    rows.append(
      el(
        "div",
        { class: "row models-agent-row" },
        mark(agent.available === false ? "idle" : "ok"),
        el(
          "div",
          { class: "row-main" },
          el("span", { class: "row-title", text: agent.label || agent.id }),
          el("span", {
            class: "row-meta",
            text: agent.id === "freehand"
              ? "API accounts apply only to Work. Chat uses " + (preferred?.label || "FreeHand’s sign-in") + "."
              : preferred ? "Change or clear this default in Agent sign-ins." :
              oldPreset ? "Older preset ignored. Choose a Work preset separately." :
              inherited ? "Uses the shared default account." :
              cur.default_model ? "Default model: " + cur.default_model :
              agent.id === "pi" ? "Choose a sign-in or API account in Chat." : "Using agent default",
          }),
        ),
        el("div", { class: "row-end models-agent-controls" }, modelSel, saveBtn),
      ),
    );
    if (agent.id === "omp" &&
        typeof modelsHubState.presetsData?.omp_work_preset === "string") {
      const row = ompWorkPreference(modelsHubState.presetsData.omp_work_preset, discoveredPresets, onRefresh);
      if (row) rows.append(row);
    }
  }
  p.body.append(rows);
  if (modelsHubState.selectedMachine === "local") p.body.append(agentSetup({ settings: data, onRecheck: (fresh) => {
    if (modelsHubState.selectedMachine !== "local" || modelsHubState.defaultsData !== data) return;
    modelsHubState.defaultsData = { ...data, harnesses: fresh.available_agents, agent_setup: fresh.agent_setup };
    onRefresh(false);
  } }));
  if (modelsHubState.selectedMachine === "local") {
    const tools = freeHandTools({
      settings: data, id: "models-install-batteries-btn",
      busy: modelsHubState.busyAction === "batteries", result: modelsHubState.batteriesResult,
      error: modelsHubState.batteriesError,
      onInstall: async () => {
        if (modelsHubState.selectedMachine !== "local" || modelsHubState.busyAction || modelsHubState.defaultsData !== data) return;
        const revision = currentSessionRevision();
        modelsHubState.busyAction = "batteries";
        modelsHubState.batteriesError = "";
        modelsHubState.batteriesResult = null;
        onRefresh(false);
        try {
          const result = await installHarnessBatteries({ harness: "freehand" });
          if (currentSessionRevision() === revision) modelsHubState.batteriesResult = result;
        } catch (error) {
          if (currentSessionRevision() === revision) modelsHubState.batteriesError = error?.message || "Could not install FreeHand tools.";
        } finally {
          if (currentSessionRevision() === revision && modelsHubState.busyAction === "batteries") {
            modelsHubState.busyAction = "";
            onRefresh(false);
          }
        }
      },
    });
    if (tools) p.body.append(tools);
  }
  frag.append(p.el);
  return frag;
}

function buildLocalTab({ hardware, recommendation, models, onRefresh }) {
  const frag = document.createDocumentFragment();
  const eng = modelsHubState.engineStatus;
  const serverRunning = Boolean(eng?.server?.running);
  const engineReady = Boolean(eng?.info?.engine_ready || eng?.binary_found);
  const job = modelsHubState.lastEngineJob;

  const enginePanel = panel("Local inference engine & servers", {
    actions: [
      el("button", {
        type: "button",
        class: "btn sm primary",
        id: "local-engine-install-btn",
        disabled: modelsHubState.busyAction === "engine-install",
        text: engineReady ? "Update engine" : "Install engine",
        on: {
          click: async () => {
            modelsHubState.busyAction = "engine-install";
            modelsHubState.actionError = "";
            onRefresh(false);
            try {
              const res = await installLocalEngine({});
              activeEngineJobId = res?.job_id || res?.job?.job_id || "";
              modelsHubState.lastEngineJob = res?.job || res;
              modelsHubState.actionNotice = "Installing local inference engine…";
            } catch (err) {
              modelsHubState.actionError = (err && err.message) || "Could not start engine install.";
            } finally {
              modelsHubState.busyAction = "";
              onRefresh(true);
            }
          },
        },
      }),
      serverRunning
        ? el("button", {
            type: "button",
            class: "btn sm",
            id: "local-server-stop-btn",
            disabled: modelsHubState.busyAction === "server-stop",
            text: "Stop server",
            on: {
              click: async () => {
                modelsHubState.busyAction = "server-stop";
                onRefresh(false);
                try {
                  await stopLocalServer();
                  modelsHubState.engineStatus = await fetchLocalEngineStatus();
                  modelsHubState.actionNotice = "Stopped local model server.";
                } catch (err) {
                  modelsHubState.actionError = (err && err.message) || "Could not stop server.";
                } finally {
                  modelsHubState.busyAction = "";
                  onRefresh(false);
                }
              },
            },
          })
        : null,
    ].filter(Boolean),
  });

  const hw = hardware?.hardware || recommendation?.hardware || {};
  const pairs = [];
  if (eng?.info?.backend || hw.backend) pairs.push(["Compute backend", String(eng?.info?.backend || hw.backend).toUpperCase()]);
  if (hw.ram_gib) pairs.push(["System RAM", Number(hw.ram_gib).toFixed(1) + " GiB"]);
  pairs.push(["Engine binary", engineReady ? "Installed" : "Not installed"]);
  pairs.push(["Server state", serverRunning ? "Running" : "Stopped"]);
  if (pairs.length) enginePanel.body.append(kv(pairs));

  if (job && job.status && job.status !== "done") {
    enginePanel.body.append(
      notice("info", `Engine setup: ${job.status}${job.percent != null ? ` (${job.percent}%)` : ""}`),
    );
  }

  const endpoints = Array.isArray(modelsHubState.serversData?.endpoints)
    ? modelsHubState.serversData.endpoints
    : [];
  if (endpoints.length) {
    const epList = el("div", { class: "rows" });
    for (const ep of endpoints) {
      epList.append(
        el(
          "div",
          { class: "row" },
          mark(ep.reachable ? "ok" : "idle"),
          el(
            "div",
            { class: "row-main" },
            el("span", { class: "row-title", text: ep.label || ep.url || ep.kind || "Server" }),
            el("span", { class: "row-meta", text: [ep.kind, ep.url].filter(Boolean).join(" · ") }),
          ),
          el("div", { class: "row-end" }, chip(ep.reachable ? "Reachable" : "Offline", ep.reachable ? "ok" : "")),
        ),
      );
    }
    enginePanel.body.append(el("h3", { class: "models-subhead", text: "Detected local & network servers" }), epList);
  }
  frag.append(enginePanel.el);

  if (recommendation) {
    frag.append(
      buildRecommendationPanel(recommendation, {
        onDownloadAndServe: async (modelId) => {
          modelsHubState.busyAction = "dl:" + modelId;
          try {
            await downloadLocalModel(modelId);
            await startLocalServer({ model_id: modelId }).catch(() => null);
            modelsHubState.actionNotice = "Download / server start requested for " + modelId + ".";
          } catch (err) {
            modelsHubState.actionError = (err && err.message) || "Could not start download.";
          } finally {
            modelsHubState.busyAction = "";
            onRefresh(true);
          }
        },
      }),
    );
  }

  // Filterable Local Model Library
  const rawModels = Array.isArray(models?.models) ? models.models : [];
  const allGrouped = groupAndFilterModels(rawModels, hardware, recommendation);
  const filtered = allGrouped.filter((m) => {
    if (modelsHubState.localFilter === "installed") return m.installed;
    if (modelsHubState.localFilter === "fit") return m.fit === "comfortable" || m.fit === "tight";
    return true;
  });

  const libPanel = panel("Local model library", { count: filtered.length });
  const filterBar = el(
    "div",
    { class: "models-filter-bar" },
    ["all", "installed", "fit"].map((f) => {
      const labels = { all: "All", installed: "On disk", fit: "Fits computer" };
      return el("button", {
        type: "button",
        class: "focus-filter",
        text: labels[f],
        attrs: { "aria-pressed": modelsHubState.localFilter === f ? "true" : "false" },
        on: {
          click: () => {
            modelsHubState.localFilter = f;
            onRefresh(false);
          },
        },
      });
    }),
  );
  libPanel.body.append(filterBar);

  if (!filtered.length) {
    libPanel.body.append(empty("No matching models found for this filter"));
  } else {
    const list = el("div", { class: "rows" });
    const dlJobs = modelsHubState.downloads || {};
    for (const m of filtered) {
      const sizeText = m.total_bytes > 0 ? formatSize(m.total_bytes) : "";
      const needsParts = [];
      if (typeof m.min_memory_gib === "number" && m.min_memory_gib > 0) {
        needsParts.push("Needs " + m.min_memory_gib + " GiB memory");
      }
      const backendsText = formatBackends(m.backends);
      if (backendsText) needsParts.push("Runs on " + backendsText);
      if (m.context) needsParts.push(Math.round(m.context / 1024) + "k context");

      const jobState = dlJobs[m.id];
      const downloading = Boolean(jobState && ["downloading", "verifying", "queued"].includes(jobState.phase));

      const actions = [];
      if (downloading) {
        const pct = jobState.total ? Math.round((Number(jobState.done || 0) / Number(jobState.total)) * 100) : 0;
        actions.push(chip(`Downloading ${pct}%`, "warn"));
        actions.push(
          el("button", {
            type: "button",
            class: "btn sm",
            text: "Cancel",
            on: {
              click: async () => {
                await cancelLocalModelDownload(m.id).catch(() => null);
                onRefresh(true);
              },
            },
          }),
        );
      } else if (m.installed) {
        actions.push(chip("On disk", "ok"));
        actions.push(
          el("button", {
            type: "button",
            class: "btn sm primary",
            text: "Start server",
            on: {
              click: async () => {
                modelsHubState.actionError = "";
                try {
                  await startLocalServer({ model_id: m.id });
                  modelsHubState.engineStatus = await fetchLocalEngineStatus();
                  modelsHubState.actionNotice = "Started server with " + (m.label || m.id) + ".";
                } catch (err) {
                  modelsHubState.actionError = (err && err.message) || "Could not start local server.";
                }
                onRefresh(false);
              },
            },
          }),
        );
        actions.push(
          el("button", {
            type: "button",
            class: "btn sm danger",
            text: "Remove",
            on: {
              click: async () => {
                modelsHubState.actionError = "";
                try {
                  await deleteLocalModel(m.id);
                  modelsHubState.actionNotice = "Removed " + (m.label || m.id) + ".";
                } catch (err) {
                  modelsHubState.actionError = (err && err.message) || "Could not remove model.";
                }
                onRefresh(true);
              },
            },
          }),
        );
      } else {
        actions.push(
          el("button", {
            type: "button",
            class: "btn sm",
            text: "Download",
            on: {
              click: async () => {
                modelsHubState.actionError = "";
                try {
                  await downloadLocalModel(m.id);
                  modelsHubState.actionNotice = "Started download for " + (m.label || m.id) + ".";
                } catch (err) {
                  modelsHubState.actionError = (err && err.message) || "Could not start download.";
                }
                onRefresh(true);
              },
            },
          }),
        );
      }

      const fitText = fitLabel(m.fit);
      list.append(
        el(
          "div",
          { class: "row" },
          mark(m.installed ? "ok" : "idle"),
          el(
            "div",
            { class: "row-main" },
            el(
              "div",
              { class: "rec-pick-head" },
              el("span", { class: "row-title", text: m.label || m.model || m.id }),
              m.isPick ? chip("Suggested", "accent") : null,
              fitText ? chip(fitText, fitChipKind(m.fit)) : null,
            ),
            m.why ? el("span", { class: "row-meta", text: m.why }) : null,
            el("div", { class: "model-meta-row" },
              sizeText ? el("span", { text: "Size: " + sizeText }) : null,
              needsParts.length ? el("span", { text: needsParts.join(" · ") }) : null,
            ),
          ),
          el("div", { class: "row-end" }, actions),
        ),
      );
    }
    libPanel.body.append(list);
  }
  if (models && models.library) {
    const libHint = el("p", {
      class: "hint models-library-hint",
      text: "Local models folder: " + models.library,
    });
    libHint.dataset.level = "build";
    libPanel.body.append(libHint);
  }
  frag.append(libPanel.el);
  return frag;
}

export function renderModels(
  root,
  {
    loading,
    error,
    hardware,
    recommendation,
    models,
    lanesData = null,
    lanesUnavailable = false,
    canChangeOrder = false,
    piSignIn = false,
    openRouterModels = false,
    providerPresets,
    activeTab = "routing",
    fromSetup = false,
    back = null,
    onOpenModelOrder,
    onRetry,
  },
) {
  const visitToken = ++modelsVisitToken;
  clear(root);
  const currentTab = normalizeModelsTab(activeTab);

  let hydrated = false;
  const refreshHub = async (reloadAsync = false) => {
    if (visitToken !== modelsVisitToken || !root.isConnected) return;
    if (reloadAsync && typeof fetch === "function") {
      try {
        const [router, defaults, presets, machines, eng, srv, dls] = await Promise.all([
          fetchModelRouter().catch(() => null),
          fetchHarnessDefaults().catch(() => null),
          fetchLocalPresets().catch(() => null),
          fetchLocalMachines().catch(() => null),
          fetchLocalEngineStatus().catch(() => null),
          fetchLocalServers().catch(() => null),
          fetchLocalModelDownloads().catch(() => null),
        ]);
        if (visitToken !== modelsVisitToken || !root.isConnected) return;
        if (router) modelsHubState.router = router;
        if (defaults) modelsHubState.defaultsData = defaults;
        if (presets) modelsHubState.presetsData = presets;
        if (machines) modelsHubState.machinesData = machines;
        if (eng) modelsHubState.engineStatus = eng;
        if (srv) modelsHubState.serversData = srv;
        if (dls && dls.jobs) modelsHubState.downloads = dls.jobs;
        if (activeEngineJobId) {
          const jobRes = await fetchLocalEngineJob(activeEngineJobId).catch(() => null);
          if (visitToken !== modelsVisitToken || !root.isConnected) return;
          if (jobRes?.job) modelsHubState.lastEngineJob = jobRes.job;
        }
      } catch (_err) {
        // Non-fatal in preview or restricted mode.
      }
      if (visitToken !== modelsVisitToken || !root.isConnected) return;
      const hasActiveDl = Object.values(modelsHubState.downloads || {}).some((j) =>
        j && ["downloading", "verifying", "queued"].includes(j.phase),
      );
      const jobRunning = modelsHubState.lastEngineJob && modelsHubState.lastEngineJob.status && modelsHubState.lastEngineJob.status !== "done" && modelsHubState.lastEngineJob.status !== "error";
      if ((hasActiveDl || jobRunning) && !activePollTimer && root.isConnected) {
        activePollTimer = setTimeout(() => {
          activePollTimer = 0;
          if (visitToken === modelsVisitToken && root.isConnected) refreshHub(true);
        }, 2000);
      }
    }
    paint();
  };

  const paint = () => {
    if (visitToken !== modelsVisitToken || !root.isConnected) return;
    clear(root);
    const routing = currentTab === "routing";
    const addProvider = el("button", {
      type: "button", class: "btn primary", id: "models-add-provider-btn",
      attrs: { "aria-label": "Add account or provider" },
      on: { click: () => openAddProviderWizard(refreshHub, { piSignIn, openRouterModels, providerPresets }) },
    }, el("span", {}, "Add account", el("span", { class: "models-wide", text: " or provider" })));
    const tabs = tabBar({
      id: "models-tabs",
      ariaLabel: "Models sections",
      active: currentTab,
      items: [
        { id: "routing", label: "Routing & Accounts" },
        { id: "agents", label: "Agents & Defaults" },
        { id: "local", label: "Local Models & Engines" },
      ],
      onSelect: (tab) => {
        const route = tab === "routing" ? "#/models" : "#/models?tab=" + tab;
        window.location.hash = route + (fromSetup ? (tab === "routing" ? "?" : "&") + "from=setup" : "");
      },
    });
    const short = { routing: "Accounts", agents: "Agents", local: "Local" };
    for (const tab of tabs.querySelectorAll("[data-tab]")) {
      const label = tab.textContent;
      tab.setAttribute("aria-label", label);
      tab.replaceChildren(el("span", { class: "models-wide", text: label }),
        el("span", { class: "models-narrow", text: short[tab.dataset.tab] }));
    }

    const page = el(
      "div",
      { class: "view models-hub-view" },
      el(
        "div",
        { class: "page-head" },
        el(
          "div",
          { class: "page-head-main" },
          el("h1", { class: "title", text: "Models", tabindex: -1 }),
        ),
        el("div", { class: "page-head-actions" },
          fromSetup ? el("a", { class: "btn sm", href: "#/first-steps", text: "Back to setup" })
            : back ? el("a", { class: "btn sm", id: "models-back", href: back.href, text: back.text }) : null,
          routing ? addProvider : null),
      ),
      el("div", { class: "models-nav" }, tabs,
        routing && canChangeOrder ? changeOrderLink(onOpenModelOrder) : null),
    );

    if (modelsHubState.actionError) {
      page.append(notice("danger", modelsHubState.actionError));
    } else if (modelsHubState.actionNotice) {
      page.append(notice("ok", modelsHubState.actionNotice));
    }

    if (!routing && loading && !recommendation && !models && !modelsHubState.router) {
      const loadPanel = panel("Loading models");
      loadPanel.body.append(skeleton(4, "models"));
      page.append(loadPanel.el);
      root.append(page);
      return;
    }

    if (error) {
      page.append(
        notice("danger", error, {
          title: "Could not load models",
          actions: [
            el("button", {
              class: "btn sm primary",
              type: "button",
              text: "Try again",
              on: { click: onRetry },
            }),
          ],
        }),
      );
    }

    if (routing) {
      page.append(el("div", { class: "models-accounts" },
        connectionAccounts(modelsHubState.router), agentProfiles(piSignIn),
        buildDefaultRouterPanel(lanesData, lanesUnavailable, refreshHub)));
      if (recommendation) page.append(buildCompactLocalSummaryCard(recommendation));
    } else if (currentTab === "agents") {
      page.append(buildAgentsDefaultsTab(refreshHub));
    } else if (currentTab === "local") {
      page.append(buildLocalTab({ hardware, recommendation, models, onRefresh: refreshHub }));
    }

    root.append(page);
  };

  paint();
  if (typeof window !== "undefined") {
    if (modelsChangedHandler) {
      window.removeEventListener("eva:models-changed", modelsChangedHandler);
    }
    modelsChangedHandler = () => {
      if (visitToken === modelsVisitToken && root.isConnected) refreshHub(true);
    };
    window.addEventListener("eva:models-changed", modelsChangedHandler);
  }
  if (!hydrated && typeof fetch === "function") {
    hydrated = true;
    refreshHub(true);
  }
}
