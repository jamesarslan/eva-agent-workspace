// Unified Models hub (#/models?tab=routing|agents|local):
// - Tab 1: Default model & unified routing (accounts + API/local routes), guided sign-in wizard, accounts.
// - Tab 2: Coding agents and defaults on the computer running Eva.
// - Tab 3: Local models & inference engine manager (install/update engine, start/stop server, download/remove models).

import { modelLibrary, stopModelLibrary, transferSetup } from "./model-library.js";
import { agentSetup, freeHandTools } from "./agent-setup.js";
import { openRouterPicker } from "./openrouter-models.js";
import { localModels } from "./local-models.js";
import { openVertex } from "./vertex-accounts.js";
import { shortModelDisplay } from "./model-connections.js";
import { clear, el } from "./dom.js";
import {
  chip,
  icon,
  commandBox,
  customSelect,
  empty,
  mark,
  notice,
  panel,
  skeleton,
  stepWizardDialog,
  tabBar,
} from "./components.js";
import {
  addModelRouterProvider,
  fetchHarnessDefaults,
  fetchLocalMachines,
  fetchLocalPresets,
  fetchModelRouter,
  installHarnessBatteries,
  currentSessionRevision,
  saveHarnessDefault,
  saveOmpWorkPreset,
  setModelRouterDefault,
} from "./api.js";
import { plainLaneKind } from "./view-settings.js";
import { addAgentProfile, agentProfiles, piSignInTitle, preferRemoteSignIn } from "./agent-profiles.js";
import { accountSetupPreview, addOpenRouterAccount, connectionAccounts, deepSeekModels, effortOptions, invalidKeyFile, openRouterKeyFile, refreshConnectionAccounts } from "./connection-accounts.js";
import { guardSavedText } from "./secrets.js";

let localView = null;
let modelsChangedHandler = null;
let modelsVisitToken = 0;
const newFilters = () => ({ source: "", query: "", limit: 8 });
let modelsHubState = {
  filters: newFilters(),
  router: null,
  routerError: "",
  defaultsData: null,
  presetsData: null,
  machinesData: null,
  selectedMachine: "local",
  busyAction: "",
  actionNotice: "",
  actionError: "",
  batteriesResult: null,
  batteriesError: "",
};

let activeProviderWizard = null;

export function stopModels() {
  stopModelLibrary();
  modelsHubState.filters = newFilters();
  activeProviderWizard?.close();
  modelsVisitToken += 1;
  localView?.stop();
  localView = null;
  if (modelsChangedHandler && typeof window !== "undefined") {
    window.removeEventListener("eva:models-changed", modelsChangedHandler);
  }
  modelsChangedHandler = null;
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
      text: "Fallback order",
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
    { id: "vertex", title: "Google Vertex AI", sub: "Gemini · Google Cloud sign-in", kind: "guide" },
    { id: "local_gguf", title: "Local model", sub: "Connect a server or download a model", kind: "local" },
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
              openAddProviderWizard(refreshHost, options));
            const error = wizardHandle?.dialog.querySelector("#provider-selection-error");
            if (!opened && error) {
              error.textContent = "Agent sign-ins aren’t available right now. Refresh Agent sign-ins in Models and try again.";
              error.scrollIntoView({ block: "nearest" });
            }
            return false;
          }
          if (picked?.id === "vertex" && options.onUseModel && !sample) {
            wizardHandle?.close();
            openVertex({ useModel:options.onUseModel, refresh:()=>refreshHost(true) });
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

function formatEffortLabel(level) {
  const key = String(level || "").trim().toLowerCase();
  if (!key || key === "auto") return "";
  if (key === "xhigh") return "XHigh";
  return key.charAt(0).toUpperCase() + key.slice(1);
}

function deriveActiveSummary(lanesData) {
  const { router, presetsData } = modelsHubState;
  const summary = router?.active_summary || presetsData?.active_summary;
  if (summary) return summary;
  // Older hosts do not report an effective Work model. Never imply that the
  // Chat choice or the first available provider is a saved project choice.
  const route = router?.active_default || router?.routes?.find(r => r.active || r.is_default);
  const lane = lanesData?.lanes?.find(l => l.enabled !== false && l.reachable);
  const active = route || lane;
  const preset = presetsData?.omp_work_preset;
  return {
    chat: active && {
      engine_label: active.agent || "Eva Native",
      provider_label: active.provider || (active.kind && !route ? plainLaneKind(active.kind) : ""),
      model: active.raw_model || active.model,
      model_label: active.label,
      thinking_level: active.reasoning_effort,
      ready: active.ready ?? active.reachable,
    },
    work: preset ? { harness_label: "OMP", preset } : { model_label: "Check agent defaults" },
  };
}

function defaultPicker(router, onRefresh) {
  const routes = (router?.routes || []).filter(r => r && r.ready !== false && r.enabled !== false &&
    r.can_set_default !== false && ["shared_provider", "api_connection", "lane", "vendor_profile"].includes(r.kind) &&
    !(r.kind === "lane" && r.connection_id));
  if (!routes.length) return null;
  const active = router.active_default;
  const key = r => r.kind + ":" + r.id;
  const picker = customSelect({
    id: "models-quick-default-select", ariaLabel: "Change default for new sessions",
    compact: true, align: "right", searchable: true, searchThreshold: 6, wideMenu: true,
    disabled: Boolean(modelsHubState.busyAction), value: "",
    options: [{ value: "", label: "Change default", disabled: true }, ...routes.map(r => ({
      value: key(r), label: r.label || r.id,
      subtitle: [r.provider, r.raw_model || r.model_display || r.model].filter(Boolean).join(" · "),
      group: r.kind === "vendor_profile" ? "Agent sign-ins" : r.kind === "lane" ? "Eva Native" : "Accounts",
      badge: (active ? key(active) === key(r) : r.active || r.is_default) ? "Current" : "",
    }))],
    onChange: value => {
      picker.setValue("");
      const route = routes.find(r => key(r) === value);
      if (!route || (active && key(active) === value)) return;
      const apply = async () => {
        modelsHubState.busyAction = "default:" + route.id;
        modelsHubState.actionError = "";
        onRefresh(false);
        try {
          const change = { kind: route.kind, id: route.id };
          if (route.kind === "shared_provider" || route.kind === "api_connection") {
            change.expected_preferred = active?.kind === "vendor_profile" ? active.id : "";
          }
          await setModelRouterDefault(change);
          await refreshConnectionAccounts();
          modelsHubState.actionNotice = "Default updated to " + (route.label || route.id) + ".";
        } catch (err) {
          modelsHubState.actionError = err?.message || "Could not update default.";
        } finally {
          modelsHubState.busyAction = "";
          onRefresh(true);
        }
      };
      if (route.kind === "lane" && route.provider === "Google Vertex") return confirmVertexDefault(route, apply);
      const scope = route.kind === "lane" ? "Eva Native will try this model first. This clears the shared default, agent defaults using that account and the preferred sign-in."
        : route.kind === "vendor_profile" ? "New chats will use this sign-in. Compatible projects without a saved choice can also use it."
        : "This replaces the preferred sign-in and shared default for compatible agents. API usage may cost money.";
      const handle = stepWizardDialog({
        id: "models-change-default", title: "Use " + (route.label || route.id) + " by default?",
        onClose: () => { if (activeProviderWizard === handle) activeProviderWizard = null; },
        steps: [{ title: "Review change", nextLabel: "Change default",
          render: () => el("div", { class: "wizard-step-body" }, el("p", { text: scope }),
            el("p", { text: "Existing chats and saved project choices stay in place." })),
          onNext: ({ close }) => { close(); apply(); return false; } }],
      });
      activeProviderWizard = handle;
    },
  });
  picker.classList.add("models-quick-default");
  return picker;
}

function sessionDefaults(lanesData, onRefresh, onAdd) {
  const summary = deriveActiveSummary(lanesData);
  const picker = defaultPicker(modelsHubState.router, onRefresh);
  const slot = (kind, title, item) => {
    if (kind === "chat" && item?.category === "local" && !item.model && !item.preset && !item.account_id &&
        modelsHubState.presetsData?.model_connections?.some(row => row.ready)) {
      return el("div", { class: "models-slot", attrs: { "data-active-slot": kind } },
        el("div", { class: "models-slot-label" }, icon(kind), title),
        el("strong", { text: "Choose in Chat" }), el("span", { class: "models-slot-detail", text: "No default selected" }));
    }
    const named = item?.preset && item.preset !== "default" && !item.preset.includes("/") &&
      item.harness === "omp" && !item.account_id;
    const model = named ? item.preset : item?.model_label || item?.model || item?.preset;
    const engine = item?.engine_label || item?.harness_label;
    const labels = [engine, named ? item.model : item?.provider_label, formatEffortLabel(item?.thinking_level)];
    const detail = [...new Set(labels.filter(v => v && v !== model))];
    if (item?.ready === false && model) detail.push("Check connection");
    return el("div", { class: "models-slot", attrs: { "data-active-slot": kind } },
      el("div", { class: "models-slot-label" }, icon(kind), title),
      el("strong", { text: model || "No model selected", title: item?.model || model || "" }),
      detail.length ? el("span", { class: "models-slot-detail" }, item?.ready === false ? mark("warn") : null, detail.join(" · ")) : null);
  };
  return el("section", { id: "models-active-summary", attrs: { "aria-label": "Defaults for new sessions" } },
    el("div", { class: "models-active-grid" },
      slot("chat", "New chats", summary?.chat), slot("work", "New projects", summary?.work)),
    el("div", { class: "models-default-controls" }, picker ||
      el("button", { class: "btn sm", type: "button", text: "Add account", on: { click: onAdd } }),
      el("a", { class: "btn quiet sm", href: "#/models?tab=agents", text: "Agent defaults" })));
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
      const statusChip = off ? chip("Off") : signedIn ? (vertex ? chip("ADC available", "ok") : null) : chip("Needs check", "warn");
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
              text: [shownModel && shownModel !== r.label ? shownModel : "", r.agent || "", detail || ""]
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
    options.push({
      value: m.selector,
      label: m.model,
      shortLabel: shortModelDisplay(m.model),
      subtitle: m.selector,
      group: formatOmpProviderLabel(m.provider),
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
    id: "agent-default-omp-work", filterGroups: true, ariaLabel: "OMP model or preset for new Work projects", compact: true, searchable: true, searchThreshold: 6, wideMenu: true,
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
    onUseModel,
    onLibraryChange,
    onPluginSetup,
    onOpenModelOrder,
    onRetry,
  },
) {
  localView?.stop();
  localView = null;
  const visitToken = ++modelsVisitToken;
  let loadToken = 0;
  const currentTab = normalizeModelsTab(activeTab);

  const local = currentTab === "local";
  const agents = currentTab === "agents";
  const refreshHub = async (reloadAsync = false, message = "") => {
    if (visitToken !== modelsVisitToken || !root.isConnected) return;
    if (local) return localView?.refresh();
    if (message) {
      modelsHubState.actionError = "";
      modelsHubState.actionNotice = message;
    }
    if (reloadAsync && typeof fetch === "function") {
      const requestId = ++loadToken;
      const current = () => visitToken === modelsVisitToken && root.isConnected && requestId === loadToken;
      let preview;
      try {
        const presetsRequest = fetchLocalPresets().catch(() => null);
        // A slow connection check must not hold up the local catalog. A short
        // delay avoids painting twice for fast responses.
        if (!agents && !modelsHubState.router && !modelsHubState.presetsData) {
          preview = setTimeout(async () => {
            const presets = await presetsRequest;
            if (!current() || !presets?.catalog?.length || modelsHubState.router || modelsHubState.presetsData) return;
            modelsHubState.presetsData = presets;
            paint();
          }, 150);
        }
        const [router, defaults, presets, machines] = await Promise.all([
          fetchModelRouter().catch(() => null),
          agents ? fetchHarnessDefaults().catch(() => null) : null,
          presetsRequest,
          agents ? fetchLocalMachines().catch(() => null) : null,
        ]);
        if (!current()) return;
        modelsHubState.router = router;
        modelsHubState.presetsData = presets;
        modelsHubState.routerError = !router && !presets ? "Could not load the model library." : "";
        if (defaults) modelsHubState.defaultsData = defaults;
        if (machines) modelsHubState.machinesData = machines;
      } catch (_err) {
        // Non-fatal in preview or restricted mode.
      } finally {
        clearTimeout(preview);
      }
      if (!current()) return;
    }
    paint();
  };

  const paint = () => {
    if (visitToken !== modelsVisitToken || !root.isConnected) return;
    const active = document.activeElement;
    const restore = active && root.contains(active) && active.closest(".model-library");
    const caret = restore && active.id === "models-search" ? [active.selectionStart, active.selectionEnd] : null;
    clear(root);
    const routing = currentTab === "routing";
    const onAdd = () => openAddProviderWizard(refreshHub, { piSignIn, openRouterModels, providerPresets, onUseModel });
    const addProvider = el("button", {
      type: "button", class: "btn primary", id: "models-add-provider-btn",
      attrs: { "aria-label": "Add account or provider" },
      on: { click: onAdd },
    }, icon("plus"), "Add provider");
    const tabs = tabBar({
      id: "models-tabs",
      ariaLabel: "Models sections",
      active: currentTab,
      items: [
        { id: "routing", label: "Overview" },
        { id: "agents", label: "Agents & defaults" },
        { id: "local", label: "Local models" },
      ],
      onSelect: (tab) => {
        const route = tab === "routing" ? "#/models" : "#/models?tab=" + tab;
        window.location.hash = route + (fromSetup ? (tab === "routing" ? "?" : "&") + "from=setup" : "");
      },
    });
    const short = { routing: "Overview", agents: "Agents", local: "Local" };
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
          !local ? el("button", { class: "btn", type: "button", text: "Transfer setup", id: "models-transfer",
        on: { click: () => transferSetup(async () => { await refreshConnectionAccounts(); refreshHub(true); }, onPluginSetup) } }) : null,
          local ? el("button", { type: "button", class: "btn primary", id: "local-add",
            on: { click: () => localView?.add() } }, icon("plus"), "Add local model") : routing ? addProvider : null),
      ),
      el("div", { class: "models-nav" }, tabs,
        routing && canChangeOrder ? changeOrderLink(onOpenModelOrder) : null),
    );

    if (modelsHubState.actionError) {
      page.append(notice("danger", modelsHubState.actionError));
    } else if (modelsHubState.actionNotice) {
      page.append(notice("ok", modelsHubState.actionNotice));
    }

    if (error && local) {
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
      const { router, presetsData, filters, routerError } = modelsHubState;
      if (routerError) page.append(notice("warn", routerError, {
        actions: [el("button", { class: "btn sm", text: "Retry", on: { click: () => refreshHub(true) } })],
      }));
      if (router || presetsData) page.append(sessionDefaults(lanesData, refreshHub, onAdd));
      const library = router || presetsData ? modelLibrary({
        catalog: router?.catalog || presetsData?.catalog, connections: presetsData?.model_connections,
        filters, onChat: onUseModel,
        onRefresh: refreshHub, current: presetsData?.omp_work_preset, onAdd,
      }) : !routerError ? skeleton(4, "model library") : null;
      const accounts = el("div", { class: "models-accounts" },
        connectionAccounts(router), agentProfiles(piSignIn),
        buildDefaultRouterPanel(lanesData, lanesUnavailable, refreshHub),
        buildCompactLocalSummaryCard(recommendation));
      page.append(el("div", { class: "models-columns" }, library, accounts));
    } else if (currentTab === "agents") {
      page.append(buildAgentsDefaultsTab(refreshHub));
    } else if (currentTab === "local") {
      localView = localModels({ hardware, recommendation, models, loading, onChat: onUseModel, onLibraryChange, onAdd });
      page.append(localView.node);
    }

    root.append(page);
    if (restore) {
      const next = active.dataset.choice ? [...page.querySelectorAll(".library-item")].find(row =>
        row.dataset.choice === active.dataset.choice) : page.querySelector(".model-library #" + (active.id || "models-search"));
      next?.focus({ preventScroll: true });
      if (next && caret) next.setSelectionRange(...caret);
    }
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
  if (!local && typeof fetch === "function") {
    refreshHub(true);
  }
}
