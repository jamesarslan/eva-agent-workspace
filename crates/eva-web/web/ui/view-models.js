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
  saveHarnessDefault,
  saveOmpWorkPreset,
  setModelRouterDefault,
  startLocalServer,
  stopLocalServer,
  updateModelOrder,
} from "./api.js";
import { plainLaneKind } from "./view-settings.js";
import { addAgentProfile, agentProfiles, piSignInTitle, preferRemoteSignIn } from "./agent-profiles.js";
import { accountSetupPreview, addOpenRouterAccount, connectionAccounts, deepSeekModels, effortOptions, invalidKeyFile, openRouterKeyFile, refreshConnectionAccounts } from "./connection-accounts.js";
import { guardSavedText } from "./secrets.js";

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

function openAddProviderWizard(refreshHost, options, returning = null) {
  const { piSignIn, openRouterModels, providerPresets } = options;
  let preview = returning?.preview || false;
  let accountRouter = modelsHubState.router;
  activeProviderWizard?.close();
  let providerChoice = "openrouter";
  // First steps opens the picker before the account list has finished loading.
  const grokPreset = providerPresets?.xai ?? modelsHubState.router?.provider_presets?.xai;
  const deepSeekPreset = providerPresets?.deepseek ?? modelsHubState.router?.provider_presets?.deepseek;
  const presets = providerPresets?.compatible ?? modelsHubState.router?.provider_presets?.compatible;
  const services = Array.isArray(presets) ? presets.filter(s => s?.id && s.name && s.base_url) : [];
  const sample = (providerPresets ?? modelsHubState.router?.provider_presets)?.sign_in_preview === true;
  const providers = [
    { id: "codex", title: "ChatGPT with Codex",
      sub: preferRemoteSignIn() ? "Chat and Work · device code" : "Chat and Work · browser or code", kind: "cli" },
    { id: "omp", title: "ChatGPT with OMP", sub: "Chat and Work · other providers too", kind: "cli" },
    ...(piSignIn ? [{ id: "pi", title: piSignInTitle(), sub: "Chat only · device code · no tools", kind: "cli" }] : []),
    { id: "claude", title: "Claude Code", sub: "Claude plan · Chat and Work", kind: "cli" },
    { id: "freehand", title: "FreeHand", sub: "Requires Turbo · Mac, Linux or WSL", kind: "cli" },
    { id: "openrouter", title: "OpenRouter API", sub: sample ? "Try a model and effort" : "Browser sign-in or API key", kind: "api" },
    ...(deepSeekPreset ? [{ id: "deepseek", title: "DeepSeek API", sub: sample ? "Try Flash or Pro" : "Flash or Pro with an API key", kind: "api" }] : []),
    { id: "openai_compat", title: services.length ? "OpenAI & compatible APIs" : "OpenAI-compatible server",
      sub: services.length ? "Groq, Mistral, Together or your server" : "Local server or HTTPS provider", kind: "api" },
    ...(grokPreset ? [{ id: "xai", title: "Grok API", sub: sample ? "Try an xAI example" : "Use an xAI API key", kind: "api" }] : []),
    { id: "vertex", title: "Google Vertex AI", sub: "Gemini setup guide", kind: "guide" },
    { id: "local_gguf", title: "Local model", sub: "Choose a download for this computer", kind: "local" },
  ];
  let wizardHandle = null;
  const chooserTitle = "Choose a provider";
  const clearAccountActions = (host) => {
    host.querySelectorAll(".wizard-foot-actions :is(#wizard-provider-save-btn, #wizard-provider-sign-in)")
      .forEach((action) => action.remove());
  };
  const stepTitle = (text) => {
    const dialog = wizardHandle?.dialog;
    if (!dialog?.open) return;
    clearAccountActions(dialog);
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
        hideNext: true,
        render: ({ next }) => {
          stepTitle(chooserTitle);
          const group = el("div", { class: "provider-groups" });
          const entries = [
            ["Agent sign-ins", sample ? "Preview only. No account needed." : "Each agent signs in separately.", providers.filter(p => p.kind === "cli")],
            ["API & local models", sample ? "Examples only. No API charges." : "Hosted APIs can charge separately.", providers.filter(p => p.kind !== "cli")],
          ];
          for (const [title, note, options] of entries) {
            const grid = el("div", { class: "wizard-provider-grid", attrs: { role: "group", "aria-label": title } });
            group.append(el("div", { class: "provider-group" }, el("h3", { text: title }),
              el("p", { class: "hint", text: note }), grid));
            for (const p of options) {
              grid.append(el("button", {
                type: "button", class: "choice-card",
                attrs: { "data-provider": p.id, "aria-description": p.sub },
                on: { click: () => {
                  providerChoice = p.id;
                  next();
                } },
              }, el("span", { class: "choice-card-title", text: p.title }),
              el("span", { class: "choice-card-desc", text: p.sub })));
            }
          }
          group.append(el("p", { class: "field-error", id: "provider-selection-error", attrs: { role: "alert" } }));
          return group;
        },
        onNext: async () => {
          const picked = providers.find((p) => p.id === providerChoice);
          if (picked?.kind === "api") {
            const [isPreview, router] = await Promise.all([
              accountSetupPreview(), modelsHubState.router || fetchModelRouter().catch(() => null),
            ]);
            if (!wizardHandle.dialog.isConnected || providerChoice !== picked.id) return false;
            preview = isPreview ?? sample;
            accountRouter = router;
          }
          if (picked?.kind === "cli") {
            const opened = await addAgentProfile(picked.id, wizardHandle, () =>
              openAddProviderWizard(refreshHost, { piSignIn, openRouterModels, providerPresets }));
            const error = wizardHandle?.dialog.querySelector("#provider-selection-error");
            if (!opened && error) {
              error.textContent = "Agent sign-ins aren’t available right now. Refresh Agent sign-ins in Models and try again.";
              error.scrollIntoView({ block: "nearest" });
            }
            return false;
          }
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
          if (picked.kind === "api") {
            const grok = picked.id === "xai";
            const deepSeek = picked.id === "deepseek";
            const compatible = picked.id === "openai_compat";
            const example = picked.id === "openrouter" && preview;
            const sampleService = preview && !example;
            let service = null;
            const labelBase = grok ? "Grok" : deepSeek ? "DeepSeek" : compatible ? "OpenAI-compatible server"
              : example ? "OpenRouter example" : "OpenRouter";
            const labels = new Set((modelsHubState.router?.routes || []).map(r => r.label?.toLowerCase()));
            const unusedLabel = base => {
              let name = base;
              for (let n = 2; labels.has(name.toLowerCase()); n++) name = base + " " + n;
              return name;
            };
            let labelVal = unusedLabel(labelBase + (sampleService ? " example" : ""));
            let modelVal = grok ? grokPreset.model : deepSeek ? deepSeekPreset.model : compatible ? ""
              : openRouterModels || example ? "openrouter/auto" : "openrouter/free";
            let nonFreeModelVal = modelVal && modelVal !== "openrouter/free" && !modelVal.endsWith(":free")
              ? modelVal : "openrouter/auto";
            let effortVal = "auto";
            let baseUrlVal = "";
            let previousUrl = "";
            let keyless = false;
            const current = accountRouter?.active_default;
            const preferred = ["vendor_profile", "shared_provider", "api_connection"].includes(current?.kind)
              || (current?.kind === "lane" && accountRouter.order?.source === "owner") ? current : null;
            const separate = accountRouter?.has_agent_defaults ?? Object.values(modelsHubState.defaultsData?.defaults?.local || {})
              .some(d => d?.default_account_id || d?.default_preset || d?.default_model);
            // Keep the reviewed revision even if the underlying Models page refreshes.
            const reviewed = returning?.expected_defaults || accountRouter?.defaults_revision;
            const canReview = Boolean(accountRouter) && reviewed !== null;
            let setDefVal = canReview && !preferred && !separate;
            const guardDefaults = () => setDefVal && !preview && reviewed ? { expected_defaults: reviewed } : {};
            if (returning && picked.id === "openrouter") {
              labelVal = returning.label;
              modelVal = returning.model;
              if (modelVal && modelVal !== "openrouter/free" && !modelVal.endsWith(":free")) nonFreeModelVal = modelVal;
              effortVal = returning.reasoning_effort;
              setDefVal = canReview && returning.set_default;
              returning = null;
            }
            let keyEntry = picked.id !== "openrouter";
            let busy = false;
            let errText = "";
            let okText = "";
            const pane = el("div", { class: "wizard-step-body" });
            const renderPane = () => {
              clear(pane);
              const manual = compatible && !service && !preview;
              const footer = wizardHandle.dialog.querySelector(".wizard-foot");
              clearAccountActions(footer);
              if (okText) {
                pane.append(notice("ok", okText), el("p", {
                  text: sampleService ? "Example only. Try selecting it in a new chat."
                    : setDefVal ? "Selected for new sessions with compatible agents. Send a message to test it."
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
                  if (manual && addressChanged()) return;
                  if (fields && !fields.valid()) return;
                  if (catalog && !catalog.parse()) {
                    modelInput.reportValidity();
                    return;
                  }
                  if (fields) {
                    labelVal = label.value;
                    if (!deepSeek) modelVal = modelInput.value;
                  }
                  if (example || (file && !credentials.open)) {
                    footer.querySelector("#wizard-provider-sign-in").click();
                    return;
                  }
                  const importing = file?.selected();
                  const missing = !labelVal.trim() ? "label" : manual && !baseUrlVal.trim() ? "url" :
                    !modelVal.trim() ? "model" : !sampleService && !keyless && !importing && !keyInput.value.trim() ? "key" : "";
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
                      provider: service?.id || picked.id,
                      ...(!sampleService && {
                        base_url: service ? "" : baseUrlVal.trim(),
                        api_key: keyless ? "" : key,
                        keyless,
                        apply_to_all_agents: setDefVal,
                      }),
                      model: modelVal.trim(),
                      reasoning_effort: service ? "auto" : effortVal,
                      set_default: setDefVal,
                      ...guardDefaults(),
                    });
                    if (!pane.isConnected) return;
                    await refreshConnectionAccounts();
                    okText = "Saved " + (saved?.label || labelVal) + " (" + (saved?.model || modelVal) + ").";
                    if (saved?.defaults_changed) {
                      setDefVal = false;
                      okText += " Defaults changed while the form was open, so we kept the newer choices.";
                    }
                    if (refreshHost && pane.isConnected) refreshHost(true);
                  } catch (err) {
                    errText = sampleService ? "Choose an unused example name and a public model ID." : err?.status === 409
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
              // Never carry private inputs, a model or a billing choice to a new destination.
              const clearDestination = () => {
                keyInput.value = modelVal = errText = "";
                keyless = setDefVal = false;
                effortVal = "auto";
              };
              const addressChanged = () => {
                const next = form.querySelector("#wizard-provider-url").value.trim();
                const changed = previousUrl && next !== previousUrl;
                previousUrl = baseUrlVal = next;
                if (!changed) return false;
                clearDestination();
                renderPane();
                pane.querySelector(next ? "#wizard-provider-model" : "#wizard-provider-url")?.focus();
                return true;
              };
              const file = picked.id === "openrouter" ? openRouterKeyFile(keyInput, "wizard-provider-key-file") : null;
              const effortSel = customSelect({
                id: "wizard-provider-effort",
                ariaLabel: "Reasoning effort",
                compact: true,
                value: effortVal,
                options: effortOptions(deepSeek, grok),
                onChange: (v) => { effortVal = v; },
              });

              const isFreeModel = (id) => {
                const trimmed = String(id || "").trim();
                return trimmed === "openrouter/free" || trimmed.endsWith(":free");
              };
              let freeOnlyInput = null;
              const syncFreeOnly = (val) => {
                const trimmed = String(val || "").trim();
                if (trimmed && !isFreeModel(trimmed)) nonFreeModelVal = trimmed;
                if (freeOnlyInput) freeOnlyInput.checked = isFreeModel(trimmed);
              };
              const modelInput = deepSeek ? customSelect({
                id: "wizard-provider-model", ariaLabel: "DeepSeek model", value: modelVal,
                options: deepSeekModels,
                onChange: v => { modelVal = v; },
              }) : el("input", {
                type: "text", id: "wizard-provider-model", value: modelVal, required: true,
                attrs: { spellcheck: "false", autocapitalize: "none", autocorrect: "off" },
                placeholder: picked.id === "openrouter" ? "provider/model or OpenRouter link"
                  : service ? "Exact " + service.name + " model ID" : "Server model ID",
                on: { input: ev => { modelVal = ev.target.value; syncFreeOnly(modelVal); } },
              });
              const catalog = picked.id === "openrouter" ? openRouterPicker({
                example,
                input: modelInput, browse: openRouterModels,
                select: (model, effort) => {
                  modelVal = model;
                  syncFreeOnly(model);
                  if (effort) { effortSel.setValue(effort); effortVal = effort; }
                },
              }) : null;
              if (catalog && openRouterModels) {
                freeOnlyInput = el("input", {
                  type: "checkbox",
                  id: "wizard-provider-openrouter-free",
                  checked: isFreeModel(modelVal),
                  on: {
                    change: (ev) => {
                      if (ev.target.checked) {
                        if (modelVal && !isFreeModel(modelVal)) nonFreeModelVal = modelVal;
                        modelVal = "openrouter/free";
                      } else {
                        modelVal = nonFreeModelVal || "openrouter/auto";
                      }
                      modelInput.value = modelVal;
                      modelInput.setCustomValidity("");
                    },
                  },
                });
              }
              // Keep Save in reach on a phone. OpenRouter has two methods,
              // so its key action belongs inside the optional key fields.
              const submit = el("button", {
                type: "submit", class: "btn primary", id: "wizard-provider-save-btn",
                attrs: { form: form.id }, disabled: busy, text: busy ? "Saving…" : sampleService ? "Add example" : "Save & connect",
              });
              if (!file) footer.querySelector(".wizard-foot-actions").append(submit);
              const keyFields = el("div", { class: "wizard-key-fields" },
                keyless ? null : el("div", { class: "field" },
                  el("label", { attrs: { for: "wizard-provider-key" }, text: service ? service.name + " API key" : "API key" }),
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
                  const signIn = footer.querySelector("#wizard-provider-sign-in");
                  signIn?.classList.toggle("primary", !keyEntry);
                  if (!keyEntry) {
                    keyInput.value = "";
                    file.clear();
                  }
                } },
              }, el("summary", { text: "Use an API key or .txt file" }), keyFields);
              if (compatible && services.length) {
                const selector = customSelect({
                  id: "wizard-provider-service", ariaLabel: "Service", value: service?.id || "custom",
                  options: [{ value: "custom", label: "Local or custom server" },
                    ...services.map(s => ({ value: s.id, label: s.name + " API" }))],
                  onChange: id => {
                    if (busy || !form.isConnected || id === (service?.id || "custom")) return;
                    service = services.find(s => s.id === id) || null;
                    clearDestination();
                    previousUrl = baseUrlVal = "";
                    labelVal = unusedLabel((service?.name || labelBase) + (preview ? " example" : ""));
                    renderPane();
                    pane.querySelector("#wizard-provider-service + button")?.focus({ preventScroll: true });
                  },
                });
                form.append(el("div", { class: "field" },
                  el("label", { attrs: { for: "wizard-provider-service" }, text: "Service" }), selector,
                  service && el("p", { class: "hint", id: "wizard-provider-target" },
                    el("code", { text: service.base_url }), " · Automatic effort.",
                    !sampleService && service.id === "openai_api" ? " API billing is separate from ChatGPT." : "")));
              }
              form.append(el("div", { class: service ? "wizard-key-fields" : "wizard-model-fields" },
                el("div", { class: "field" },
                  el("label", { attrs: { for: "wizard-provider-label" }, text: example || sampleService ? "Example name" : "Display name" }),
                  el("input", {
                    type: "text",
                    id: "wizard-provider-label",
                    attrs: catalog || service ? { maxlength: "48" } : {},
                    required: true,
                    value: labelVal,
                    placeholder: "e.g. Studio",
                    on: { input: (ev) => { labelVal = ev.target.value; } },
                  }),
                ),
                manual ? el("div", { class: "field" },
                  el("label", { attrs: { for: "wizard-provider-url" }, text: "Base URL" }),
                  el("input", {
                    type: "url", id: "wizard-provider-url", required: true,
                    value: baseUrlVal, placeholder: "Server URL ending in /v1",
                    on: { input: (ev) => { baseUrlVal = ev.target.value; }, change: addressChanged },
                  }),
                ) : null,
                manual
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
                  el("label", { attrs: { for: "wizard-provider-model" }, text: catalog ? "Model ID or page link" : deepSeek ? "Model" : "Model ID" }),
                  modelInput,
                ),
                !service && el("div", { class: "field" },
                  el("label", { attrs: { for: "wizard-provider-effort" }, text: "Reasoning effort" }),
                  effortSel,
                ),
                freeOnlyInput ? el("label", { class: "wizard-inline-check" },
                  freeOnlyInput,
                  el("span", { text: "Free models only (openrouter/free)" }),
                ) : null,
                catalog?.control,
              ));
              if (!file && !keyless && !sampleService) form.append(credentials);
              form.append(
                el("label", { class: "memory-toggle-row" },
                  el("input", {
                    type: "checkbox",
                    id: "wizard-provider-apply-all",
                    disabled: !canReview,
                    checked: setDefVal,
                    on: { change: (ev) => { setDefVal = Boolean(ev.target.checked); } },
                  }),
                  el("span", { class: "memory-toggle-copy" },
                    el("span", { class: "memory-toggle-title", text: "Use as default" }),
                    el("span", { class: "memory-toggle-desc", text: "Eva Native, OMP, Pi Chat and compatible FreeHand Work sessions." }),
                    preferred ? el("span", { class: "memory-toggle-desc", text: "Replaces " + preferred.label + " as default. Both accounts stay saved." }) : null,
                    separate ? el("span", { class: "memory-toggle-desc", text: "Overrides individual agent defaults on this computer." }) : null,
                    !canReview ? el("span", { class: "memory-toggle-desc", text: "Couldn’t load defaults. Save first, then choose a default in Models." }) : null,
                  ),
                ),
                el("p", { class: "hint", text: example || sampleService ? "Preview only. Use a sample name and public model ID." : keyless
                  ? "Your local server receives prompts and tool results."
                  : "Your provider receives prompts and tool results. Usage may cost money." }),
              );
              if (grok && !preview) form.append(el("p", { class: "hint", id: "wizard-provider-target" },
                "Use an xAI API key for ", el("code", { text: grokPreset.base_url }), ". Grok subscriptions are separate."));
              if (deepSeek && !preview) form.append(el("p", { class: "hint", id: "wizard-provider-target" },
                "Use a DeepSeek API key for ", el("code", { text: deepSeekPreset.base_url }),
                ". DeepSeek Harness and OpenRouter use separate sign-ins."));
              const label = form.querySelector("#wizard-provider-label");
              const fields = catalog || service || preview
                ? guardSavedText(label, ...(deepSeek ? [] : [modelInput])) : null;
              if (fields) form.append(fields.warning);
              if (catalog) {
                const verb = example ? "Preview" : "Sign in";
                const method = example ? " OpenRouter" : openRouterModels ? " with OpenRouter" : " for OpenRouter Free";
                footer.querySelector(".wizard-foot-actions").append(el("button", {
                  id: "wizard-provider-sign-in", class: !keyEntry ? "btn primary" : "btn", type: "button",
                  attrs: { "aria-label": verb + method },
                  on: { click: () => {
                    if (busy || !form.isConnected || !fields.valid()) return;
                    if (!catalog?.parse()) { modelInput.reportValidity(); return; }
                    if (!label.reportValidity() || !label.value.trim()) return label.focus();
                    const choice = openRouterModels || example ? {
                      model: modelInput.value.trim(), reasoning_effort: effortVal, set_default: setDefVal,
                        ...guardDefaults(),
                    } : null;
                    const name = label.value.trim();
                    const revision = currentSessionRevision();
                    const back = choice && (() => {
                      if (!activeProviderWizard && revision === currentSessionRevision()) {
                        openAddProviderWizard(refreshHost, options, { ...choice, label: name, preview });
                      }
                    });
                    if (addOpenRouterAccount(name, choice, back, preview)) {
                      keyInput.value = "";
                      file.clear();
                      wizardHandle?.close();
                    } else {
                      errText = "OpenRouter sign-in is unavailable. Try again or use a key.";
                      renderPane();
                    }
                  } },
                }, el("span", {}, verb, el("span", { class: "models-wide", text: method }))));
                if (!example) form.append(el("span", { class: "hint", text: openRouterModels
                  ? "Use a browser or one-time code."
                  : "Choose the API key option for a specific model." }));
              }
              if (file && !example) form.append(credentials);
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
  if (returning) wizardHandle.goTo(1);
}

function shortModelDisplay(raw) {
  const text = String(raw || "").trim();
  if (!text) return "";
  const noAt = text.split("@")[0];
  const parts = noAt.split("/");
  return parts[parts.length - 1] || noAt;
}

function formatEffortLabel(level) {
  const key = String(level || "").trim().toLowerCase();
  if (!key || key === "auto") return "";
  if (key === "xhigh") return "XHigh";
  return key.charAt(0).toUpperCase() + key.slice(1);
}

function categoryChip(category, label = "", provider = "") {
  const cat = String(category || "").trim().toLowerCase();
  const prov = String(provider || "").toLowerCase();
  if (cat === "subscription") return chip(label || "Subscription", "ok");
  if (cat === "federated_api") {
    return chip(label || (prov.includes("openrouter") ? "OpenRouter" : "Federated"), "accent");
  }
  if (cat === "cloud") {
    return chip(label || (prov.includes("vertex") ? "Vertex AI" : "Cloud"), "ok");
  }
  if (cat === "local") return chip(label || "Local");
  if (cat === "default") return chip(label || "Default", "accent");
  return label ? chip(label) : null;
}

function inferRouteCategory(r) {
  if (!r) return { category: "", label: "" };
  if (r.category) {
    const prov = String(r.provider || "").toLowerCase();
    const fallbackLabel = r.category === "subscription" ? "Subscription"
      : r.category === "federated_api" ? (prov.includes("openrouter") ? "OpenRouter" : "Federated")
      : r.category === "cloud" ? (prov.includes("vertex") ? "Vertex AI" : "Cloud")
      : r.category === "local" ? "Local" : "";
    return { category: r.category, label: r.category_label || fallbackLabel };
  }
  const prov = String(r.provider || "").toLowerCase();
  const lbl = String(r.label || "").toLowerCase();
  if (r.kind === "vendor_profile") return { category: "subscription", label: "Subscription" };
  if (prov.includes("vertex") || lbl.includes("vertex")) return { category: "cloud", label: "Vertex AI" };
  if (prov.includes("openrouter") || lbl.includes("openrouter")) return { category: "federated_api", label: "OpenRouter" };
  if (r.keyless || prov === "local" || lbl.includes("local")) return { category: "local", label: "Local" };
  if (r.kind === "shared_provider" || r.kind === "api_connection") return { category: "cloud", label: "API" };
  return { category: "local", label: "Local" };
}

function deriveActiveSummary(lanesData) {
  const router = modelsHubState.router;
  if (router?.active_summary && (router.active_summary.chat || router.active_summary.work)) {
    return router.active_summary;
  }
  const routes = Array.isArray(router?.routes) ? router.routes : [];
  const activeDef = router?.active_default || routes.find((r) => r && (r.active || r.is_default)) || null;
  const presets = modelsHubState.presetsData;
  const lanes = Array.isArray(lanesData?.lanes)
    ? lanesData.lanes
    : Array.isArray(router?.lanes)
      ? router.lanes
      : [];
  const firstReadyLane = lanes.find((l) => l && l.enabled !== false && l.reachable === true) || null;
  if (!activeDef && !firstReadyLane && !presets) return null;

  const defCat = inferRouteCategory(activeDef || firstReadyLane);
  const chatModel = activeDef?.raw_model || activeDef?.model_display || activeDef?.model || firstReadyLane?.model || firstReadyLane?.label || "";
  const chatEngine = activeDef?.agent || (activeDef?.kind === "vendor_profile" ? activeDef.agent : "eva");
  const engineNames = { eva: "Eva Native", harness: "Eva Native", omp: "OMP", codex: "Codex", claude: "Claude Code", pi: "Pi", freehand: "FreeHand" };
  const chat = {
    engine: chatEngine || "eva",
    engine_label: engineNames[chatEngine] || "Eva Native",
    category: defCat.category,
    category_label: defCat.label,
    provider: activeDef?.provider || firstReadyLane?.kind || "",
    provider_label: activeDef?.provider || (firstReadyLane ? plainLaneKind(firstReadyLane.kind) : ""),
    model: chatModel,
    model_label: activeDef?.label || shortModelDisplay(chatModel) || "Not configured",
    thinking_level: activeDef?.reasoning_effort && activeDef.reasoning_effort !== "auto" ? activeDef.reasoning_effort : "",
    ready: Boolean(activeDef ? activeDef.ready !== false : firstReadyLane),
  };

  const ompPreset = presets?.omp_work_preset || "";
  const workHarness = presets?.preferred_harness || (activeDef?.kind === "vendor_profile" ? activeDef.agent : "omp");
  const workPresetObj = Array.isArray(presets?.presets)
    ? presets.presets.find((p) => p.harness === workHarness && p.name === (ompPreset || "default")) ||
      presets.presets.find((p) => p.harness === workHarness && p.active)
    : null;
  const workModel = activeDef?.kind === "shared_provider"
    ? (activeDef.raw_model || activeDef.model || "")
    : (ompPreset && ompPreset.includes("/") ? ompPreset : workPresetObj?.model || chatModel);
  const workCat = activeDef?.kind === "shared_provider"
    ? defCat
    : workModel.startsWith("google-vertex/")
      ? { category: "cloud", label: "Vertex AI" }
      : workHarness === "omp" || workHarness === "claude" || workHarness === "codex"
        ? { category: "subscription", label: "Subscription" }
        : defCat;
  const work = {
    harness: workHarness,
    harness_label: engineNames[workHarness] || workHarness,
    category: workCat.category,
    category_label: workCat.label,
    provider: workPresetObj?.provider || activeDef?.provider || "",
    provider_label: workPresetObj?.provider ? formatOmpProviderLabel(workPresetObj.provider) : (activeDef?.provider || ""),
    model: workModel,
    model_label: activeDef?.kind === "shared_provider"
      ? activeDef.label
      : shortModelDisplay(workModel) || workPresetObj?.label || "Default",
    thinking_level: workPresetObj?.thinking_level || (activeDef?.reasoning_effort && activeDef.reasoning_effort !== "auto" ? activeDef.reasoning_effort : ""),
    preset: ompPreset || workPresetObj?.name || "default",
    ready: Boolean(activeDef?.ready !== false || workPresetObj?.ready !== false || firstReadyLane),
  };

  const fallback_order = lanes
    .filter((l) => l && l.id)
    .map((l, idx) => {
      const cat = inferRouteCategory({ provider: l.kind, label: l.label });
      return {
        id: l.id,
        label: l.label || l.id,
        category: cat.category,
        provider: plainLaneKind(l.kind),
        model: l.model || "",
        on: l.enabled !== false,
        ready: l.enabled !== false && l.reachable === true,
        is_first: idx === 0,
      };
    });

  return { chat, work, fallback_order };
}

function buildActiveSummaryBanner(lanesData, { canChangeOrder = false, onOpenModelOrder = null, onRefresh = null } = {}) {
  const summary = deriveActiveSummary(lanesData);
  if (!summary) return null;
  const router = modelsHubState.router;
  const routes = Array.isArray(router?.routes) ? router.routes : [];
  const switchable = routes.filter((r) =>
    r && r.ready !== false && r.enabled !== false && r.can_set_default !== false &&
    ["shared_provider", "lane", "vendor_profile"].includes(r.kind) &&
    !(r.kind === "lane" && r.connection_id));

  let quickSwitcher = null;
  if (switchable.length > 1) {
    const activeDef = router?.active_default;
    const activeKey = activeDef ? activeDef.kind + ":" + activeDef.id : "";
    const opts = switchable.map((r) => {
      const cat = inferRouteCategory(r);
      const isCur = activeDef ? activeDef.kind === r.kind && activeDef.id === r.id : Boolean(r.active || r.is_default);
      return {
        value: r.kind + ":" + r.id,
        label: r.label || r.id,
        shortLabel: r.label || r.id,
        subtitle: [r.provider, r.raw_model || r.model_display || r.model].filter(Boolean).join(" · "),
        group: isCur ? "Current default" : (cat.label || "Available"),
        badge: isCur ? "Default" : cat.label,
        badgeKind: isCur ? "accent" : (cat.category === "local" ? "" : "ok"),
      };
    });
    quickSwitcher = customSelect({
      id: "models-quick-default-select",
      ariaLabel: "Quick switch default route",
      compact: true,
      align: "right",
      searchable: true,
      searchThreshold: 6,
      wideMenu: true,
      disabled: Boolean(modelsHubState.busyAction),
      value: opts.some((o) => o.value === activeKey) ? activeKey : opts[0].value,
      options: opts,
      onChange: (nextKey) => {
        const picked = switchable.find((r) => r.kind + ":" + r.id === nextKey);
        if (!picked) return;
        const apply = async () => {
          modelsHubState.busyAction = "default:" + picked.id;
          modelsHubState.actionError = "";
          if (onRefresh) onRefresh(false);
          try {
            await setModelRouterDefault({ kind: picked.kind, id: picked.id });
            await refreshConnectionAccounts();
            modelsHubState.actionNotice = "Default updated to " + (picked.label || picked.id) + ".";
          } catch (err) {
            modelsHubState.actionError = (err && err.message) || "Could not update default.";
          } finally {
            modelsHubState.busyAction = "";
            if (onRefresh) onRefresh(true);
          }
        };
        if (picked.kind === "lane" && picked.provider === "Google Vertex") {
          confirmVertexDefault(picked, apply);
        } else {
          apply();
        }
      },
    });
    quickSwitcher.classList.add("models-quick-default");
  }

  const slotCard = (title, slot, kind) => {
    if (!slot) return null;
    const engineLabel = kind === "chat" ? slot.engine_label || slot.engine : slot.harness_label || slot.harness;
    const modelLabel = slot.model_label || shortModelDisplay(slot.model) || slot.preset || "Not set";
    const effortText = formatEffortLabel(slot.thinking_level);
    const metaParts = [
      slot.provider_label && slot.provider_label !== modelLabel ? slot.provider_label : "",
      slot.model && slot.model !== modelLabel && shortModelDisplay(slot.model) !== modelLabel ? slot.model : "",
    ].filter(Boolean);
    return el(
      "div",
      { class: "models-active-card", attrs: { "data-active-slot": kind } },
      el(
        "div",
        { class: "models-active-card-head" },
        el("span", { class: "models-active-slot-label" }, mark(slot.ready ? "ok" : "warn"), el("span", { text: title })),
        el(
          "span",
          { class: "models-active-badges" },
          categoryChip(slot.category, slot.category_label, slot.provider),
          effortText ? chip(effortText, "accent") : null,
        ),
      ),
      el(
        "div",
        { class: "models-active-card-main" },
        engineLabel ? el("span", { class: "models-active-engine", text: engineLabel }) : null,
        el("strong", { class: "models-active-model", text: modelLabel }),
      ),
      metaParts.length ? el("span", { class: "models-active-meta", text: metaParts.join(" · ") }) : null,
    );
  };

  const fallbackList = Array.isArray(summary.fallback_order) ? summary.fallback_order.filter((f) => f && f.id) : [];
  let fallbackStrip = null;
  if (fallbackList.length > 0) {
    const pills = fallbackList.slice(0, 5).map((item, idx) => {
      const canPromote = canChangeOrder && idx > 0 && item.on !== false && !modelsHubState.busyAction;
      return el(
        "span",
        { class: "models-fallback-pill" + (idx === 0 ? " is-first" : "") + (item.on === false ? " is-off" : "") },
        el("span", { class: "models-fallback-rank", text: "#" + String(idx + 1) }),
        mark(item.on === false ? "idle" : item.ready ? "ok" : "warn"),
        el("span", { class: "models-fallback-name", text: item.label || item.id }),
        canPromote
          ? el("button", {
              type: "button",
              class: "models-fallback-promote",
              text: "Make #1",
              attrs: { "aria-label": "Make " + (item.label || item.id) + " first in fallback order" },
              on: {
                click: async () => {
                  modelsHubState.busyAction = "order:" + item.id;
                  modelsHubState.actionError = "";
                  if (onRefresh) onRefresh(false);
                  try {
                    await updateModelOrder({ first: item.id });
                    modelsHubState.actionNotice = (item.label || item.id) + " is now #1 in fallback order.";
                  } catch (err) {
                    modelsHubState.actionError = (err && err.message) || "Could not update fallback order.";
                  } finally {
                    modelsHubState.busyAction = "";
                    if (onRefresh) onRefresh(true);
                  }
                },
              },
            })
          : null,
      );
    });
    fallbackStrip = el(
      "div",
      { class: "models-fallback-strip" },
      el("span", { class: "models-fallback-label", text: "Fallback order" }),
      el("div", { class: "models-fallback-pills" }, pills),
      canChangeOrder && onOpenModelOrder
        ? el("button", {
            type: "button",
            class: "btn sm quiet models-fallback-edit",
            text: "Reorder",
            on: { click: () => onOpenModelOrder() },
          })
        : null,
    );
  }

  return el(
    "section",
    { class: "models-active-summary", id: "models-active-summary", attrs: { "aria-label": "Active models right now" } },
    el(
      "div",
      { class: "models-active-head" },
      el("h2", { class: "models-active-heading", text: "Active right now" }),
      quickSwitcher ? el("div", { class: "models-active-actions" }, quickSwitcher) : null,
    ),
    el("div", { class: "models-active-grid" }, slotCard("Active Chat", summary.chat, "chat"), slotCard("Active Work", summary.work, "work")),
    fallbackStrip,
  );
}

function buildDetectedSubscriptionsPanel() {
  const catalog = Array.isArray(modelsHubState.router?.catalog) ? modelsHubState.router.catalog : [];
  const ompEntries = catalog.filter((c) => c && c.kind === "omp_model");
  const cliEntries = catalog.filter((c) => c && c.kind === "detected_cli");
  if (!ompEntries.length && !cliEntries.length) return null;

  const p = panel("Subscriptions & providers on this PC", { id: "models-detected-subscriptions" });
  p.body.append(
    el("p", {
      class: "model-account-intro",
      text: "Detected subscriptions and local CLIs ready for Chat and Work.",
    }),
  );

  const rows = el("div", { class: "rows" });
  const grouped = new Map();
  for (const item of ompEntries) {
    const key = String(item.provider || "omp").toLowerCase();
    if (!grouped.has(key)) {
      grouped.set(key, {
        provider: item.provider || "omp",
        title: item.group_label || (formatOmpProviderLabel(item.provider) + " · OMP"),
        category: item.category || "subscription",
        category_label: item.category_label || "",
        items: [],
      });
    }
    grouped.get(key).items.push(item);
  }

  for (const grp of grouped.values()) {
    const isDef = grp.items.some((i) => i.is_default || i.is_chat_default || i.is_work_default);
    const readyCount = grp.items.filter((i) => i.ready !== false).length;
    const sampleModels = grp.items.slice(0, 3).map((i) => shortModelDisplay(i.model_label || i.model || i.selector)).filter(Boolean);
    const hasReasoning = grp.items.some((i) => i.reasoning || (Array.isArray(i.thinking_levels) && i.thinking_levels.length > 0));
    const firstItem = grp.items.find((i) => i.is_default) || grp.items[0];
    const meta = [
      grp.items.length + (grp.items.length === 1 ? " model" : " models"),
      sampleModels.length ? sampleModels.join(", ") + (grp.items.length > 3 ? "…" : "") : "",
      hasReasoning ? "Thinking effort supported" : "",
    ].filter(Boolean);

    const actions = el(
      "div",
      { class: "model-account-actions" },
      firstItem?.selector
        ? el("button", {
            type: "button",
            class: "btn sm",
            text: "Use in Chat",
            on: {
              click: () => {
                try {
                  localStorage.setItem("eva.chat.ompModel", firstItem.selector);
                } catch (_err) {
                  // Ignore storage errors in restricted environments.
                }
                window.location.hash = "#/chat";
              },
            },
          })
        : null,
      el("a", { class: "btn sm quiet", href: "#/models?tab=agents", text: "Work default" }),
    );

    rows.append(
      el(
        "div",
        { class: "row models-catalog-row" + (isDef ? " is-default" : "") },
        mark(readyCount > 0 ? "ok" : "idle"),
        el(
          "div",
          { class: "row-main" },
          el(
            "div",
            { class: "model-account-name" },
            el("span", { class: "row-title", text: grp.title }),
            isDef ? chip("Default", "accent") : null,
            categoryChip(grp.category, grp.category_label, grp.provider),
            readyCount > 0 ? chip("Ready", "ok") : null,
          ),
          el("span", { class: "row-meta", text: meta.join(" · ") }),
        ),
        actions,
      ),
    );
  }

  for (const cli of cliEntries) {
    const isDef = Boolean(cli.is_default || cli.is_chat_default || cli.is_work_default);
    rows.append(
      el(
        "div",
        { class: "row models-catalog-row" + (isDef ? " is-default" : "") },
        mark(cli.ready ? "ok" : "idle"),
        el(
          "div",
          { class: "row-main" },
          el(
            "div",
            { class: "model-account-name" },
            el("span", { class: "row-title", text: cli.provider_label || cli.model_label || cli.engine || "CLI" }),
            isDef ? chip("Default", "accent") : null,
            categoryChip(cli.category || "subscription", cli.category_label || "Subscription", cli.provider),
            cli.ready ? chip("Ready", "ok") : chip("Detected"),
          ),
          el("span", { class: "row-meta", text: cli.detail || "Installed CLI on this computer" }),
        ),
        el(
          "div",
          { class: "model-account-actions" },
          el("a", { class: "btn sm quiet", href: "#/chat", text: "Open Chat" }),
        ),
      ),
    );
  }

  p.countNode.textContent = String(grouped.size + cliEntries.length);
  p.body.append(rows);
  return p.el;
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
      const routeCat = inferRouteCategory(r);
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
              categoryChip(routeCat.category, routeCat.label, r.provider),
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

const OMP_THINKING_LEVELS = new Set(["off", "minimal", "low", "medium", "high", "xhigh", "max"]);

function formatOmpProviderLabel(raw) {
  const key = String(raw || "").trim().toLowerCase();
  const known = {
    "google-vertex": "Google Vertex",
    google: "Google",
    anthropic: "Anthropic",
    "openai-codex": "OpenAI Codex",
    openai: "OpenAI",
    openrouter: "OpenRouter",
    deepseek: "DeepSeek",
    xai: "xAI",
    "github-copilot": "GitHub Copilot",
  };
  if (known[key]) return known[key];
  return key
    .split(/[-_]+/)
    .filter(Boolean)
    .map((part) => part.charAt(0).toUpperCase() + part.slice(1))
    .join(" ") || "OMP";
}

function splitOmpModelSelector(raw, models) {
  const value = String(raw || "").trim();
  if (!value || !value.includes("/")) return { base: value, thinking: "" };
  if (models.some((m) => m.selector === value)) return { base: value, thinking: "" };
  const idx = value.lastIndexOf(":");
  if (idx > 0) {
    const base = value.slice(0, idx);
    const level = value.slice(idx + 1).toLowerCase();
    if (base.includes("/") && OMP_THINKING_LEVELS.has(level)) {
      return { base, thinking: level };
    }
  }
  return { base: value, thinking: "" };
}

function ompWorkPreference(current, presets, ompModels, onRefresh) {
  const named = presets.filter(p => p.harness === "omp" && p.source === "omp_config" && p.name &&
    p.name.toLowerCase() !== "default");
  const liveModels = (Array.isArray(ompModels) ? ompModels : [])
    .filter(m => m && typeof m.selector === "string" && m.selector.includes("/") && typeof m.provider === "string" && (typeof m.model === "string" || typeof m.id === "string"))
    .map(m => ({ ...m, model: String(m.model || m.id) }));
  if (!named.length && !liveModels.length && !current) return null;
  const parsedCurrent = splitOmpModelSelector(current, liveModels);
  const options = [{ value: "", label: "Follow OMP account default", badge: "Default", badgeKind: "accent" }];
  const presetGroup = liveModels.length ? "Saved Presets" : "";
  for (const p of named) {
    if (options.some(o => o.value === p.name)) continue;
    const disabled = !p.ready || named.filter(other => other.name === p.name).length !== 1 ||
      !/^[\p{L}\p{N}][\p{L}\p{N}._ -]*$/u.test(p.name) || p.name !== p.name.trim() || p.name.length > 96;
    const label = [p.name, p.model].filter(Boolean).join(" · ");
    options.push({ value: p.name, label: label + (disabled ? " (unavailable)" : ""), group: presetGroup, badge: "Preset", disabled });
  }
  for (const m of liveModels) {
    if (options.some(o => o.value === m.selector)) continue;
    const thinking = Array.isArray(m.thinking) ? m.thinking : [];
    const provKey = String(m.provider || "").toLowerCase();
    const badge = provKey === "google-vertex" ? "Vertex AI"
      : provKey === "openrouter" ? "OpenRouter"
      : ["local", "ollama", "lm-studio", "llama.cpp"].includes(provKey) ? "Local" : "Subscription";
    const badgeKind = badge === "OpenRouter" ? "accent" : badge === "Local" ? "" : "ok";
    options.push({
      value: m.selector,
      label: m.model,
      shortLabel: shortModelDisplay(m.model),
      subtitle: thinking.length ? "Thinking: " + thinking.map(formatEffortLabel).join(", ") : formatOmpProviderLabel(m.provider),
      group: formatOmpProviderLabel(m.provider) + (badge === "Local" || badge === "OpenRouter" ? "" : " · " + badge),
      badge,
      badgeKind,
    });
  }
  if (parsedCurrent.base && !options.some(o => o.value === parsedCurrent.base)) {
    const keepDirect = parsedCurrent.base.includes("/");
    options.push({
      value: parsedCurrent.base,
      label: parsedCurrent.base + (keepDirect ? "" : " (unavailable)"),
      disabled: !keepDirect,
    });
  }
  let selectedBase = parsedCurrent.base;
  let selectedThinking = parsedCurrent.thinking;
  const composed = () => selectedBase && selectedThinking && selectedBase.includes("/")
    ? selectedBase + ":" + selectedThinking : selectedBase;
  const thinkingPicker = customSelect({
    id: "agent-default-omp-work-thinking",
    ariaLabel: "OMP thinking level for new Work projects",
    compact: true,
    value: selectedThinking,
    options: [{ value: "", label: "Default thinking" }],
    onChange: value => {
      selectedThinking = value;
      syncButtons();
    },
  });
  thinkingPicker.classList.add("omp-thinking-select");
  const syncThinking = () => {
    const live = liveModels.find(m => m.selector === selectedBase);
    const levels = Array.isArray(live?.thinking) ? live.thinking : [];
    if (levels.length) {
      if (selectedThinking && !levels.includes(selectedThinking)) selectedThinking = "";
      thinkingPicker.hidden = false;
      thinkingPicker.setOptions([
        { value: "", label: "Default thinking" },
        ...levels.map(lvl => ({ value: lvl, label: lvl === "xhigh" ? "XHigh" : lvl.charAt(0).toUpperCase() + lvl.slice(1) })),
      ], selectedThinking);
    } else {
      thinkingPicker.hidden = true;
      if (!selectedBase.includes("/")) selectedThinking = "";
    }
  };
  const syncButtons = () => {
    const nextVal = composed();
    const valid = options.some(o => o.value === selectedBase && !o.disabled);
    save.disabled = nextVal === current || !valid;
    cancel.hidden = nextVal === current;
  };
  const picker = customSelect({
    id: "agent-default-omp-work", ariaLabel: "OMP model or preset for new Work projects", compact: true, searchable: true, searchThreshold: 6, wideMenu: true,
    value: selectedBase, options,
    onChange: value => {
      selectedBase = value;
      if (!value.includes("/")) selectedThinking = "";
      syncThinking();
      syncButtons();
    },
  });
  const cancel = el("button", { type: "button", class: "btn sm", text: "Cancel", hidden: true,
    on: { click: () => {
      selectedBase = parsedCurrent.base;
      selectedThinking = parsedCurrent.thinking;
      picker.setValue(selectedBase);
      syncThinking();
      syncButtons();
    } },
  });
  const save = el("button", { type: "button", class: "btn sm", text: "Save", disabled: true,
    on: { click: async () => {
      const preset = composed();
      save.disabled = true;
      cancel.hidden = true;
      modelsHubState.actionError = "";
      try {
        await saveOmpWorkPreset(current, preset);
        modelsHubState.actionNotice = preset ? "Saved an OMP model or preset for new Work projects." : "Work now follows the OMP account default.";
      } catch (err) {
        modelsHubState.actionError = err?.message || "Could not save the OMP Work preset.";
      } finally {
        onRefresh(true);
      }
    } },
  });
  syncThinking();
  syncButtons();
  return el("div", { class: "row models-agent-row", id: "omp-work-preference" },
    el("div", { class: "row-main" },
      el("span", { class: "row-title", text: liveModels.length ? "OMP model or preset for Work" : "OMP preset for Work" }),
      el("span", { class: "row-meta", text: liveModels.length
        ? "Pick any model from OMP’s signed-in providers or a saved preset for new Work projects. Chat and saved projects stay unchanged."
        : "A preset overrides the OMP account default for new Work projects and uses OMP’s own sign-in. Chat and saved projects stay unchanged." })),
    el("div", { class: "row-end models-agent-controls" }, picker, thinkingPicker, cancel, save));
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
        label: [r.label, r.account_id && r.account_label, r.raw_model || r.model,
          agentId === "freehand" && r.connection_id ? "Work only" : ""].filter(Boolean).join(" · "),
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
      const ompModels = Array.isArray(modelsHubState.presetsData?.omp?.models)
        ? modelsHubState.presetsData.omp.models
        : [];
      const row = ompWorkPreference(modelsHubState.presetsData.omp_work_preset, discoveredPresets, ompModels, onRefresh);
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
      const summaryBanner = buildActiveSummaryBanner(lanesData, {
        canChangeOrder,
        onOpenModelOrder,
        onRefresh: refreshHub,
      });
      if (summaryBanner) page.append(summaryBanner);
      const detectedPanel = buildDetectedSubscriptionsPanel();
      page.append(el("div", { class: "models-accounts" },
        connectionAccounts(modelsHubState.router), agentProfiles(piSignIn),
        detectedPanel,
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
