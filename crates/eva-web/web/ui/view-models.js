// The Models pages (#/models?tab=…):
// - no tab: the default models, what takes over, the accounts and Advanced (see models-overview.js).
// - agents: coding agents and their defaults on the computer running Eva.
// - library: every model in one list, and the OMP presets.
// - local: local models and the program that runs them.

import { repairAccount } from "./account-row.js";
import { loadMenu } from "./model-store.js";
import { modelsOverview } from "./models-overview.js";
import { nativePresetDetail } from "./chat-model-picker.js";
import { openNativePresets } from "./native-presets.js";
import { modelLibrary, stopModelLibrary, transferSetup } from "./model-library.js";
import { agentSetup, freeHandTools } from "./agent-setup.js";
import { openRouterPicker } from "./openrouter-models.js";
import { defaultNow, localModels } from "./local-models.js";
import { openVertex } from "./vertex-accounts.js";
import { shortModelDisplay } from "./model-connections.js";
import { clear, el } from "./dom.js";
import {
  icon,
  commandBox,
  customSelect,
  mark,
  notice,
  panel,
  skeleton,
  stepWizardDialog,
} from "./components.js";
import {
  addModelRouterProvider,
  fetchHarnessDefaults,
  fetchLocalMachines,
  fetchLocalPresets,
  fetchLocalServers,
  fetchModelRouter,
  installHarnessBatteries,
  currentSessionRevision,
  saveHarnessDefault,
  saveOmpWorkPreset,
} from "./api.js";
import { addAgentProfile, agentProfiles, piSignInTitle, preferRemoteSignIn, readyProgramAccounts, signInAgain, signInGroups, signOutAgent, useAgentSignIn } from "./agent-profiles.js";
import { addFoundServer, foundHere, newServers } from "./found-here.js";
import { openAcpProgram, openChatGpt, openKey, openReady, signInList } from "./sign-in-list.js";
import { accountSetupPreview, accountsAreExamples, accountsNeedingSignIn, addOpenRouterAccount, connectionAccounts, deepSeekModels, effortOptions, firstLook, invalidKeyFile, openRouterKeyFile, refreshConnectionAccounts, removeServiceAccount, serviceAccounts } from "./connection-accounts.js";
import { guardSavedText } from "./secrets.js";
import { onResume, openDraft, resumeHere, setOpener, takeDraft, viewState } from "./drafts.js";

let localView = null;
let modelsChangedHandler = null;
let modelsVisitToken = 0;
const PAGE_TITLES = { routing: "Models", agents: "Agent programs", library: "Presets and all models", local: "Local models" };
const newFilters = () => ({ source: "", query: "", limit: 8 });
let modelsHubState = {
  filters: newFilters(),
  router: null,
  routerError: "",
  defaultsData: null,
  presetsData: null,
  machinesData: null,
  servers: [],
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
  modelsHubState.servers = [];
  modelsHubState.actionNotice = modelsHubState.actionError = "";
  modelsHubState.batteriesResult = null;
  modelsHubState.batteriesError = "";
  if (modelsHubState.busyAction === "batteries") modelsHubState.busyAction = "";
}

function normalizeModelsTab(raw) {
  const t = String(raw || "").trim().toLowerCase();
  if (t === "agents" || t === "harnesses") return "agents";
  if (t === "library" || t === "presets") return "library";
  if (t === "local") return "local";
  return "routing";
}

function vertexGuide() {
  const section = (title, ...content) => el("details", { class: "wizard-relay" },
    el("summary", { text: title }), ...content);
  return el("div", { class: "wizard-step-body", id: "vertex-guide" },
    el("h3", { text: "Gemini on Google Vertex AI" }),
    el("p", { text: "Sign in with a Vertex AI API key or Google Cloud sign-in (ADC). Google Cloud charges for model use." }),
    section("With an API key",
      el("p", { text: "Run this in a terminal on the computer running Eva. Eva keeps the key in this computer’s credential vault." }),
      commandBox("eva lanes add vertex --service vertex --model gemini-4-neon --key-from-vault")),
    section("Set up Google Cloud sign-in",
      el("p", { text: "Use a Google Cloud project with billing and the Vertex AI API enabled, with Application Default Credentials (ADC) for the user running Eva. If ADC is already set up, keep it." }),
      el("p", { text: "Run this in a terminal on the computer running Eva only if needed. It replaces that user’s previous ADC sign-in, which other apps may use." }),
      commandBox(preferRemoteSignIn() ? "gcloud auth application-default login --no-launch-browser" : "gcloud auth application-default login"),
      el("p", { text: preferRemoteSignIn()
        ? "Open the link on this device. Enter the code in the terminal where you started gcloud. Keep it out of Eva and chat."
        : "A regular gcloud login is separate. Never paste the output of gcloud into Eva." })),
    section("Use with Eva Native",
      el("p", { text: "Already listed in Models? Choose it there as the default model, or pick it in Chat or for one Work session." }),
      el("p", { text: "Otherwise, add a connection to eva.toml on the Eva host and restart Eva. Replace the example project and choose a supported model and location." }),
      notice("warn", "The first [[lanes]] entry replaces the older [models] list. Keep any existing models you need in the new list."),
      el("pre", { text: ['[[lanes]]', 'id = "vertex"', 'label = "Google Vertex AI"', 'kind = "vertex"',
        'enabled = true', 'project_id = "example-project"', 'location = "global"', 'model = "gemini-4-neon"'].join("\n") })),
    section("Use with OMP",
      el("p", { text: "Make GOOGLE_CLOUD_PROJECT and GOOGLE_CLOUD_LOCATION available to the process running Eva. In OMP, use /models to set the default role to a model such as google-vertex/gemini-4-neon." }),
      el("p", { text: "In Chat or Work, choose OMP and Agent default. To save a preset for Work, use /modelpreset save vertex in OMP, then choose it in Models → Advanced → Agent programs. OMP controls its models and sign-in." })),
  );
}

const serviceNotes = {
  openai_api: " API billing is separate from ChatGPT.",
  anthropic: " API billing is separate from a Claude plan. For a plan, use Claude Code.",
  gemini: " API billing is separate from Antigravity and Vertex AI.",
};

// Only a plain server address is kept. One with a sign-in or a query can hold a secret.
function plainAddress(text) {
  try {
    const url = new URL(text);
    return url.username || url.password || url.search || url.hash ? "" : text;
  } catch {
    return /[@?#]/.test(text) ? "" : text;
  }
}

// `draft` is an unfinished form to continue: names, addresses and models only. Keys, "Use as
// default" and the no-key choice are asked again. `start` opens the form of one found key. That
// form has a draft of its own, so the draft of another account stays where it is. `returning`
// comes back from a sign-in in another dialog, with everything the form held.
function openAddProviderWizard(refreshHost, options, { returning = null, draft = null, start = null } = {}) {
  const draftKey = returning?.key || draft?.key || start?.key || "new";
  if (!returning) draft ||= takeDraft("provider", draftKey);
  const draftLabel = returning?.title || draft?.label || start?.title || "Add an account";
  const { piSignIn, openRouterModels, providerPresets } = options;
  let preview = returning?.preview ?? start?.preview ?? false;
  let accountRouter = modelsHubState.router;
  activeProviderWizard?.close();
  const first = (start || returning || draft?.data)?.provider || "";
  let providerChoice = first || "openrouter";
  // First steps opens the picker before the account list has finished loading.
  const grokPreset = providerPresets?.xai ?? modelsHubState.router?.provider_presets?.xai;
  const deepSeekPreset = providerPresets?.deepseek ?? modelsHubState.router?.provider_presets?.deepseek;
  const openRouterPreset = providerPresets?.openrouter ?? modelsHubState.router?.provider_presets?.openrouter;
  const presets = providerPresets?.compatible ?? modelsHubState.router?.provider_presets?.compatible;
  const services = Array.isArray(presets) ? presets.filter(s => s?.id && s.name && s.base_url) : [];
  const sample = (providerPresets ?? modelsHubState.router?.provider_presets)?.sign_in_preview === true;
  const envKeys = modelsHubState.router?.env_keys || [];
  const keyFor = id => envKeys.find(key => key.provider === id);
  const keySub = (id, text) => keyFor(id) && !keyFor(id).in_use ? "Key found in " + keyFor(id).name : text;
  const hosted = (id, title, text) => services.some(s => s.id === id)
    ? [{ id, title, sub: sample ? "Try an example" : keySub(id, text), kind: "api" }] : [];
  const providers = [
    { id: "codex", title: "ChatGPT with Codex",
      sub: preferRemoteSignIn() ? "Chat and Work · device code" : "Chat and Work · browser or code", kind: "cli" },
    { id: "claude", title: "Claude Code", sub: "Claude plan · Chat and Work", kind: "cli" },
    { id: "agy", title: "Google Antigravity", sub: "Google plan · Chat only", kind: "cli" },
    { id: "omp", title: "ChatGPT with OMP", sub: "Chat and Work · other providers too", kind: "cli" },
    ...(piSignIn ? [{ id: "pi", title: piSignInTitle(), sub: "Chat only · device code · no tools", kind: "cli" }] : []),
    { id: "freehand", title: "FreeHand", sub: "Requires Turbo · Mac, Linux or WSL", kind: "cli" },
    { id: "openrouter", title: "OpenRouter API", sub: sample ? "Try a model and effort" : keySub("openrouter", "Browser sign-in or API key"), kind: "api" },
    ...(sample && accountsAreExamples() !== false ? [] : [{ id: "openrouter_free", title: "OpenRouter Free", sub: "Separate account, free models only", kind: "free" }]),
    ...hosted("anthropic", "Anthropic API", "Claude models with an API key"),
    ...hosted("gemini", "Gemini API", "Gemini models with an API key"),
    ...(deepSeekPreset ? [{ id: "deepseek", title: "DeepSeek API", sub: sample ? "Try Flash or Pro" : keySub("deepseek", "Flash or Pro with an API key"), kind: "api" }] : []),
    { id: "openai_compat", title: services.length ? "OpenAI & compatible APIs" : "OpenAI-compatible server",
      sub: services.length ? "Groq, Mistral, Together or your server" : "Your server or HTTPS provider", kind: "api" },
    ...(grokPreset ? [{ id: "xai", title: "Grok API", sub: sample ? "Try an xAI example" : keySub("xai", "Use an xAI API key"), kind: "api" }] : []),
    { id: "vertex", title: "Google Vertex AI", sub: "Gemini with an API key or Google Cloud sign-in", kind: "guide" },
    ...options.servers().map(server => ({ id: "server:" + server.base, title: server.name, sub: server.detail, kind: "server", server })),
    { id: "local_gguf", title: "Local model", sub: "Connect a server or download a model", kind: "local" },
  ];
  let wizardHandle = null;
  let unfinished = null;
  // Another dialog or page takes over. What was typed here stays parked.
  let leaving = false;
  const leave = () => {
    leaving = true;
    wizardHandle?.close();
  };
  let keyLost = !start && draft?.data.key ? first : "";
  let keyTyped = false;
  // What was typed for each provider, so stepping back to the list loses nothing.
  const typed = structuredClone((returning || draft?.data)?.typed || {});
  const restored = Boolean(draft || Object.keys(typed).length);
  let readForm = null;
  const rememberForm = () => {
    if (readForm) Object.assign(typed, readForm());
    readForm = null;
  };
  const allTyped = () => ({ ...typed, ...readForm?.() });
  const reopen = (more = {}) => openAddProviderWizard(refreshHost, options,
    { returning: { key: draftKey, title: draftLabel, ...more } });
  const chooserTitle = "Add an account";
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
      if (leaving) unfinished?.park();
      else unfinished?.end();
    },
    onDismiss: () => unfinished?.park(),
    onCancel: () => unfinished?.discard(),
    title: chooserTitle,
    steps: [
      {
        title: "Choose provider",
        hideNext: true,
        render: ({ next }) => {
          stepTitle(chooserTitle);
          rememberForm();
          const group = el("div", { class: "provider-groups" });
          const entries = [
            ["Subscriptions", sample ? "Preview only. No account needed." : "Each agent signs in separately.", ["cli"]],
            ["API keys and cloud", sample ? "Examples only. No API charges." : "Hosted APIs can charge separately.", ["api", "free", "guide"]],
            ["On this computer", "", ["server", "local"]],
          ].map(([title, note, kinds]) => [title, note, providers.filter(p => kinds.includes(p.kind))]);
          for (const [title, note, options] of entries) {
            const grid = el("div", { class: "wizard-provider-grid", attrs: { role: "group", "aria-label": title } });
            group.append(el("div", { class: "provider-group" }, el("h3", { text: title }),
              note ? el("p", { class: "hint", text: note }) : null, grid));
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
            leaving = true;
            const opened = await addAgentProfile(picked.id, wizardHandle, () => reopen({ typed }));
            leaving = false;
            const error = wizardHandle?.dialog.querySelector("#provider-selection-error");
            if (!opened && error) {
              error.textContent = "Agent sign-ins aren’t available right now. Refresh Agent sign-ins in Models and try again.";
              error.scrollIntoView({ block: "nearest" });
            }
            return false;
          }
          if (picked?.kind === "server") {
            leave();
            options.onServer(picked.server);
            return false;
          }
          if (picked?.kind === "free") {
            const isPreview = await accountSetupPreview();
            if (!wizardHandle.dialog.isConnected || providerChoice !== picked.id) return false;
            const opened = addOpenRouterAccount("", null, null, isPreview);
            if (opened) leave();
            else wizardHandle.dialog.querySelector("#provider-selection-error").textContent =
              "OpenRouter accounts aren’t available right now. Refresh Models and try again.";
            return false;
          }
          if (picked?.id === "vertex" && options.onUseModel && !sample) {
            leave();
            vertexForm(refreshHost, options);
            return false;
          }
          if (picked && picked.kind === "local") {
            leave();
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
            const fixed = services.find(s => s.id === picked.id) || null;
            const compatible = picked.id === "openai_compat" || Boolean(fixed);
            const example = picked.id === "openrouter" && preview;
            const sampleService = preview && !example;
            let service = fixed;
            const labelBase = grok ? "Grok" : deepSeek ? "DeepSeek" : fixed ? fixed.name : compatible ? "OpenAI-compatible server"
              : example ? "OpenRouter example" : "OpenRouter";
            const labels = new Set((modelsHubState.router?.routes || []).map(r => r.label?.toLowerCase()));
            const unusedLabel = base => {
              let name = base;
              for (let n = 2; labels.has(name.toLowerCase()); n++) name = base + " " + n;
              return name;
            };
            let labelVal = unusedLabel(labelBase + (sampleService ? " example" : ""));
            let modelVal = grok ? grokPreset.model : deepSeek ? deepSeekPreset.model : compatible ? service?.model || ""
              : openRouterModels || example ? "openrouter/auto" : "openrouter/free";
            let nonFreeModelVal = modelVal && modelVal !== "openrouter/free" && !modelVal.endsWith(":free")
              ? modelVal : "openrouter/auto";
            // Eva's own table of what each service takes. A person's own server can take any level.
            const efforts = (grok ? grokPreset : deepSeek ? deepSeekPreset : compatible ? null : openRouterPreset)?.efforts;
            let effortVal = "auto";
            let baseUrlVal = "";
            let previousUrl = "";
            let keyless = false;
            // A key that is already set on Eva's computer. The account saves its name only.
            const foundKey = () => preview ? null : keyFor(service?.id || picked.id);
            const offerFoundKey = () => Boolean(foundKey() && !foundKey().in_use);
            let useFound = offerFoundKey();
            const chooseService = next => {
              service = next;
              modelVal = service?.model || "";
              useFound = offerFoundKey();
              previousUrl = baseUrlVal = "";
              labelVal = unusedLabel((service?.name || labelBase) + (preview ? " example" : ""));
            };
            const current = accountRouter?.active_default;
            const preferred = ["vendor_profile", "shared_provider", "api_connection"].includes(current?.kind)
              || (current?.kind === "lane" && accountRouter.order?.source === "owner") ? current : null;
            const separate = accountRouter?.has_agent_defaults ?? Object.values(modelsHubState.defaultsData?.defaults?.local || {})
              .some(d => d?.default_account_id || d?.default_preset || d?.default_model);
            // Keep the reviewed revision even if the underlying Models page refreshes.
            const back = returning?.provider === picked.id ? returning : null;
            returning = null;
            const reviewed = back?.expected_defaults || accountRouter?.defaults_revision;
            const canReview = Boolean(accountRouter) && reviewed !== null;
            let setDefVal = canReview && !preferred && !separate;
            const guardDefaults = () => setDefVal && !preview && reviewed ? { expected_defaults: reviewed } : {};
            if (back) setDefVal = canReview && back.set_default;
            const values = () => ({ service: service?.id || "", label: labelVal, url: plainAddress(baseUrlVal),
              model: modelVal, effort: effortVal, found: useFound });
            const untouched = JSON.stringify(values());
            // A found key opens its own form once. After that the form is what was typed in it.
            const opened = start?.provider === picked.id ? start : null;
            start = null;
            const wanted = compatible && !fixed ? services.find(s => s.id === opened?.service) || null : null;
            const before = typed[picked.id];
            if (wanted && before?.service !== wanted.id) chooseService(wanted);
            else if (before) {
              if (compatible && !fixed) service = services.find(s => s.id === before.service) || null;
              ({ label: labelVal, model: modelVal, effort: effortVal } = before);
              baseUrlVal = previousUrl = before.url;
              if (modelVal && modelVal !== "openrouter/free" && !modelVal.endsWith(":free")) nonFreeModelVal = modelVal;
              useFound = Boolean(foundKey() && (before.found ?? offerFoundKey()));
            }
            if (opened) useFound = Boolean(foundKey());
            let keyEntry = picked.id !== "openrouter" || useFound || keyLost === picked.id;
            let saved = false;
            readForm = () => saved ? { [picked.id]: undefined }
              : JSON.stringify(values()) !== untouched ? { [picked.id]: values() } : {};
            let busy = false;
            let errText = "";
            let okText = "";
            let keyProblem = "";
            const pane = el("div", { class: "wizard-step-body" });
            const renderPane = () => {
              clear(pane);
              const manual = compatible && !service && !preview;
              const footer = wizardHandle.dialog.querySelector(".wizard-foot");
              clearAccountActions(footer);
              if (okText) {
                pane.append(notice(keyProblem ? "warn" : "ok", okText), el("p", {
                  text: keyProblem || (sampleService ? "Example only. Try selecting it in a new chat."
                    : setDefVal ? "New chats and sessions use it from now on. Send a message to test it."
                    : "Choose it from the account menu when starting a chat or session."),
                }), el("div", { class: "actions" },
                  el("a", { class: "btn primary", href: "#/first-steps", text: "Continue setup", on: { click: () => wizardHandle?.close() } }),
                  el("button", { class: "btn", type: "button", text: "Done", on: { click: () => wizardHandle?.close() } })));
                if (pane.isConnected) footer.hidden = true;
                pane.querySelector("a").focus();
                return;
              }
              if (errText) pane.append(notice("danger", errText));
              if (keyLost === picked.id) pane.append(notice("info", "Your draft is back without its API key. Enter the key again."));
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
                  const importing = !useFound && file?.selected();
                  const missing = !labelVal.trim() ? "label" : manual && !baseUrlVal.trim() ? "url" :
                    !modelVal.trim() ? "model" : !sampleService && !keyless && !useFound && !importing && !keyInput.value.trim() ? "key" : "";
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
                    const added = await unfinished.submit(() => addModelRouterProvider({
                      label: labelVal.trim(),
                      provider: service?.id || picked.id,
                      ...(!sampleService && {
                        base_url: service ? "" : baseUrlVal.trim(),
                        ...(useFound ? { api_key_env: foundKey().name } : { api_key: keyless ? "" : key }),
                        keyless,
                        apply_to_all_agents: setDefVal,
                      }),
                      model: modelVal.trim(),
                      reasoning_effort: service ? "auto" : effortVal,
                      set_default: setDefVal,
                      ...guardDefaults(),
                    }));
                    saved = true;
                    if (!pane.isConnected) return;
                    await refreshConnectionAccounts();
                    okText = "Saved " + (added?.label || labelVal) + " (" + (added?.model || modelVal) + ").";
                    if (added?.defaults_changed) {
                      setDefVal = false;
                      okText += " Defaults changed while the form was open, so we kept the newer choices.";
                    }
                    if (!preview && added?.id) keyProblem = await firstLook("shared:" + added.id);
                    if (refreshHost && pane.isConnected) refreshHost(true);
                  } catch (err) {
                    errText = sampleService ? "Choose an unused example name and a public model ID."
                      : err?.code === "effort_unavailable" ? err.message : err?.status === 409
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
                on: { input: () => { keyLost = ""; keyTyped = keyInput.value !== ""; } },
              });
              // Never carry private inputs, a model or a billing choice to a new destination.
              const clearDestination = () => {
                keyInput.value = modelVal = errText = "";
                keyless = setDefVal = useFound = false;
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
                options: effortOptions(efforts, effortVal),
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
              const ready = foundKey();
              const keyFields = el("div", { class: "wizard-key-fields" },
                ready ? el("label", { class: "memory-toggle-row" },
                  el("input", { type: "checkbox", id: "wizard-provider-found-key", checked: useFound,
                    on: { change: ev => {
                      useFound = ev.target.checked;
                      keyInput.value = errText = "";
                      file?.clear();
                      renderPane();
                      pane.querySelector("#wizard-provider-found-key").focus({ preventScroll: true });
                    } } }),
                  el("span", { class: "memory-toggle-copy" },
                    el("span", { class: "memory-toggle-title", text: "Use the key in " + ready.name }),
                    el("span", { class: "memory-toggle-desc", text: "Eva saves this name, not the key. The variable must stay set where Eva runs." }))) : null,
                keyless || useFound ? null : el("div", { class: "field" },
                  el("label", { attrs: { for: "wizard-provider-key" }, text: service ? service.name + " API key" : "API key" }),
                  keyInput,
                ),
                useFound ? null : file?.control,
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
              if (compatible && services.length && !fixed) {
                const selector = customSelect({
                  id: "wizard-provider-service", ariaLabel: "Service", value: service?.id || "custom",
                  options: [{ value: "custom", label: "Local or custom server" },
                    ...services.map(s => ({ value: s.id, label: s.name + " API" }))],
                  onChange: id => {
                    if (busy || !form.isConnected || id === (service?.id || "custom")) return;
                    clearDestination();
                    chooseService(services.find(s => s.id === id) || null);
                    renderPane();
                    pane.querySelector("#wizard-provider-service + button")?.focus({ preventScroll: true });
                  },
                });
                form.append(el("div", { class: "field" },
                  el("label", { attrs: { for: "wizard-provider-service" }, text: "Service" }), selector));
              }
              if (service) form.append(el("p", { class: "hint", id: "wizard-provider-target" },
                el("code", { text: service.base_url }), " · Automatic effort.", sampleService ? "" : serviceNotes[service.id] || ""));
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
                    labelVal = label.value.trim();
                    modelVal = modelInput.value.trim();
                    const held = { provider: picked.id, typed: allTyped(), preview };
                    const choice = openRouterModels || example ? {
                      model: modelInput.value.trim(), reasoning_effort: effortVal, set_default: setDefVal,
                        ...guardDefaults(),
                    } : null;
                    const name = labelVal;
                    const revision = currentSessionRevision();
                    const back = choice && (() => {
                      if (!activeProviderWizard && revision === currentSessionRevision()) {
                        reopen({ ...choice, ...held });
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
  unfinished = openDraft("provider", {
    key: draftKey, label: draftLabel, root: wizardHandle.dialog, restored,
    // Eva never keeps the key. It only notes that one has to be entered again.
    snapshot: () => ({ provider: readForm ? providerChoice : "", typed: allTyped(), key: keyTyped,
      scroll: wizardHandle.dialog.querySelector(".dialog-body").scrollTop }),
    compare: () => [allTyped(), keyTyped],
  });
  if (start || (returning && first)) {
    wizardHandle.goTo(1);
    // Opening the form of a found key is not a change yet.
    unfinished.rebase();
  } else if (first) {
    wizardHandle.dialog.querySelector('[data-provider="' + first + '"]')?.click();
  }
}

function vertexForm(refreshHost, options, draft = null) {
  openVertex({ useModel: options.onUseModel, refresh: () => refreshHost(true), draft });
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
        ...levels.map(lvl => ({ value: lvl, label: lvl === "xhigh" ? "Extra high" : lvl.charAt(0).toUpperCase() + lvl.slice(1) })),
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
  // The remembered computer may have been removed since.
  if (modelsHubState.machinesData && !machinesList.some((m) => m.id === modelsHubState.selectedMachine)) {
    modelsHubState.selectedMachine = "local";
  }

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

// OpenRouter, xAI and DeepSeek have their own forms. The other services share one.
function startFor(key) {
  return { provider: key.provider === "openai_api" || ["groq", "mistral", "together"].includes(key.provider)
    ? "openai_compat" : key.provider, service: key.provider, key: "key:" + key.name, title: key.provider_name + " API key" };
}

export function renderModels(
  root,
  {
    loading,
    error,
    hardware,
    recommendation,
    models,
    piSignIn = false,
    openRouterModels = false,
    providerPresets,
    activeTab = "routing",
    repair = "",
    onRepair,
    signIn = "",
    onSignIn,
    fromSetup = false,
    back = null,
    onUseModel,
    onLibraryChange,
    onPluginSetup,
    onRetry,
  },
) {
  localView?.stop();
  localView = null;
  const visitToken = ++modelsVisitToken;
  // The search, source and computer chosen here stay for this tab. Signing out clears them.
  const seen = viewState("models");
  if (!seen.filters) {
    seen.filters = newFilters();
    modelsHubState.selectedMachine = "local";
  }
  modelsHubState.filters = seen.filters;
  let loadToken = 0;
  let routerLoad = null;
  let pickToken = 0;
  const currentTab = normalizeModelsTab(activeTab);

  const local = currentTab === "local";
  const agents = currentTab === "agents";
  const library = currentTab === "library";
  const nativeName = el("span", { class: "truncate", hidden: true });
  let nativeRevision = 0;
  const nativeButton = el("button", { type: "button", class: "btn", id: "models-native-presets",
    attrs: { "aria-haspopup": "dialog" }, on: { click: () => openNativePresets(preset => {
      nativeRevision++;
      displayNative(preset);
    }) } }, "Native presets", nativeName);
  function displayNative(preset) {
    nativeName.hidden = !preset;
    nativeName.textContent = preset ? "· " + preset.name : "";
    nativeButton.title = preset ? preset.name + " · " + nativePresetDetail(preset) : "";
  }
  displayNative(modelsHubState.router?.active_native_preset);
  const ensureRouter = () => modelsHubState.router
    ? Promise.resolve(modelsHubState.router)
    : (routerLoad || fetchModelRouter().catch(() => null));
  const refreshHub = async (reloadAsync = false, message = "") => {
    if (visitToken !== modelsVisitToken || !root.isConnected) return;
    if (local) return localView?.refresh();
    if (message) {
      modelsHubState.actionError = "";
      modelsHubState.actionNotice = message;
    }
    if (reloadAsync && typeof fetch === "function") {
      if (currentTab === "routing") loadMenu({ force: true });
      ways?.refresh();
      const requestId = ++loadToken;
      const readingNative = nativeRevision;
      const current = () => visitToken === modelsVisitToken && root.isConnected && requestId === loadToken;
      let preview;
      try {
        const presetsRequest = fetchLocalPresets().catch(() => null);
        const routerRequest = fetchModelRouter().catch(() => null);
        routerLoad = routerRequest;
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
          routerRequest,
          agents ? fetchHarnessDefaults().catch(() => null) : null,
          presetsRequest,
          agents ? fetchLocalMachines().catch(() => null) : null,
        ]);
        if (routerLoad === routerRequest) routerLoad = null;
        if (!current()) return;
        modelsHubState.router = router;
        if (router && nativeRevision === readingNative) displayNative(router.active_native_preset);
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
    // The wizard needs the providers this visit found, so a draft waits for them.
    if (reloadAsync) {
      const owner = { get isConnected() { return visitToken === modelsVisitToken && root.isConnected; } };
      setOpener("provider", (draft) => openAddProviderWizard(refreshHub, wizardOptions, { draft }), { owner });
      if (!onResume("vertex", (draft) => vertexForm(refreshHub, wizardOptions, draft), { owner }) &&
          !document.querySelector("dialog[open]")) resumeHere("provider") || resumeHere("preset");
    }
  };

  // One model is saved at once. More than one needs a choice, and a server that asks for a key
  // needs the reason, so both open the same dialog as Local models.
  const useServer = async (server, trigger) => {
    if (trigger) trigger.disabled = true;
    let added = null, failed = false;
    try {
      added = await addFoundServer(server);
    } catch {
      failed = true;
    }
    if (visitToken !== modelsVisitToken || !root.isConnected) return;
    if (failed) {
      modelsHubState.actionError = "Could not add " + server.name + ". Try again, or add it in Local models.";
      return paint();
    }
    if (!added) {
      if (trigger) trigger.disabled = false;
      localView?.stop();
      localView = localModels({ hardware, recommendation, models, loading: true, onChat: onUseModel, onConnected: connected,
        onAdd: () => root.querySelector("#models-add-provider-btn")?.click() });
      return localView.add(server.base);
    }
    connected("Added " + added.label + ". " + defaultNow(added.isDefault));
  };
  const connected = async (message = "") => {
    await refreshConnectionAccounts();
    const shown = Boolean(ways && !ways.node.hidden);
    refreshHub(true, shown ? "" : message);
    if (message && shown) ways.say(message);
  };

  // Without the saved accounts, a server that is already in use would look new.
  const servers = () => modelsHubState.router ? newServers(modelsHubState.servers, modelsHubState.router.routes) : [];
  const wizardOptions = { piSignIn, openRouterModels, providerPresets, onUseModel, servers, onServer: useServer };

  const openProgram = async (one, fn) => {
    const opened = await fn(one.agent);
    if (!opened && visitToken === modelsVisitToken) {
      const text = "The sign-in of " + one.name + " isn’t available right now. Refresh the models and try again.";
      if (ways && !ways.node.hidden) ways.say(text, true);
      else {
        modelsHubState.actionError = text;
        paint();
      }
    }
  };
  const openOpenRouter = async (preview, token) => {
    const [isPreview, router] = await Promise.all([accountSetupPreview(), ensureRouter()]);
    if (visitToken !== modelsVisitToken || !root.isConnected || token !== pickToken || document.querySelector("dialog[open]")) return;
    if (router && !modelsHubState.router) modelsHubState.router = router;
    openAddProviderWizard(refreshHub, wizardOptions, {
      start: { provider: "openrouter", key: "sign-in:openrouter", title: "OpenRouter", preview: isPreview ?? preview },
    });
  };
  // Every row of the list goes the way that it names. A program signs in with its own window or code.
  const takeSignIn = async (one, report) => {
    const preview = report?.preview === true;
    const rows = report?.sign_ins || [];
    const token = ++pickToken;
    const livePick = () => visitToken === modelsVisitToken && root.isConnected && token === pickToken && !document.querySelector("dialog[open]");
    if (one.kind === "no") {
      ways?.say(one.why, true);
      return;
    }
    if (one.kind === "chatgpt") {
      const hasCodex = !preview && Array.isArray(one.accounts) && one.accounts.some(a => a?.ready === true);
      const codexAccounts = hasCodex ? await readyProgramAccounts("codex", one.accounts) : [];
      if (!livePick()) return;
      openChatGpt(one, {
        preview,
        codexAccounts,
        onUseModel,
        onCodexUse: () => openProgram(one, useAgentSignIn),
        onCodexSignIn: () => openProgram(one, signInAgain),
        onCodexAdd: () => openProgram(one, addAgentProfile),
        onCodexSignOut: acc => signOutAgent({ id: acc.id, agent: "codex", label: acc.label }),
        onChanged: connected,
      });
      return;
    }
    if (one.kind === "program" && one.acp) {
      openAcpProgram(one, {
        preview,
        onUse: onUseModel ? engine => onUseModel(engine, "", "") : null,
        onRefresh: () => ways?.refresh(),
      });
      return;
    }
    if (one.ready && !preview && one.kind === "program") {
      const accounts = await readyProgramAccounts(one.agent, one.accounts);
      if (!livePick()) return;
      openReady(one, {
        accounts,
        onUse: () => openProgram(one, useAgentSignIn),
        onAnother: () => openProgram(one, addAgentProfile),
        onSignOut: acc => signOutAgent({ id: acc.id, agent: one.agent, label: acc.label }),
      });
      return;
    }
    if (one.ready && !preview && (one.kind === "openrouter" || one.kind === "key")) {
      // A list that is on its way knows an account that was added a moment ago. The old one does not.
      const [isPreview, router] = await Promise.all([accountSetupPreview(), routerLoad || ensureRouter()]);
      if (!livePick()) return;
      if (router) {
        modelsHubState.router = router;
        connectionAccounts(router);
      }
      const accounts = await serviceAccounts(one);
      if (!livePick()) return;
      openReady(one, {
        accounts: accounts.filter(a => a.removable),
        onUse: () => {
          const acc = accounts.find(a => a.ready) || accounts[0];
          if (acc && onUseModel) {
            const issue = onUseModel("harness", "", acc.id);
            if (issue && ways) ways.say(issue, true);
          } else if (acc) {
            document.querySelector('.model-account-row[data-account="' + acc.id + '"]')?.scrollIntoView({ block: "center" });
          } else if (one.kind === "openrouter") {
            openOpenRouter(isPreview ?? preview, ++pickToken);
          } else {
            openKey(one, { preview, rows, onAdded: connected });
          }
        },
        onAnother: () => one.kind === "openrouter"
          ? openOpenRouter(isPreview ?? preview, ++pickToken)
          : openKey(one, { preview, rows, onAdded: connected }),
        onSignOut: acc => removeServiceAccount(acc.id),
      });
      return;
    }
    if (one.kind === "program") {
      await openProgram(one, signInAgain);
    } else if (one.kind === "openrouter") {
      await openOpenRouter(preview, token);
    } else if (one.kind === "google" && !preview) vertexForm(refreshHub, wizardOptions);
    else if (one.kind === "google") openAddProviderWizard(refreshHub, wizardOptions, { start: { provider: "vertex", key: "sign-in:google", title: "Google" } });
    else if (one.kind === "local") window.location.hash = "#/models?tab=local";
    else openKey(one, { preview, rows, onAdded: connected });
  };
  const ways = currentTab === "routing" ? signInList({
    onPick: takeSignIn,
    onKey: (anyKey, pasted, report) => openKey(anyKey, { preview: report?.preview === true, initialKey: pasted, rows: report?.sign_ins || [], onAdded: connected }),
    wanted: signIn,
    onWanted: onSignIn,
  }) : null;

  let paintFound = () => {};
  // The overview stays in place while its parts change, so that an open menu or a focused button
  // of a row is not lost. Everything else is drawn again.
  let overview = null;
  const paintNotices = (box, withRouter = true) => {
    const { actionError, actionNotice, routerError } = modelsHubState;
    box.replaceChildren(...[
      actionError ? notice("danger", actionError) : actionNotice ? notice("ok", actionNotice) : null,
      withRouter && routerError ? notice("warn", routerError, {
        actions: [el("button", { class: "btn sm", text: "Retry", on: { click: () => refreshHub(true) } })],
      }) : null,
    ].filter(Boolean));
  };
  const paint = () => {
    if (visitToken !== modelsVisitToken || !root.isConnected) return;
    if (overview?.page.isConnected) {
      connectionAccounts(modelsHubState.router);
      paintNotices(overview.notices);
      return paintFound();
    }
    const active = document.activeElement;
    const restore = active && root.contains(active) && active.closest(".model-library");
    const caret = restore && active.id === "models-search" ? [active.selectionStart, active.selectionEnd] : null;
    clear(root);
    const routing = currentTab === "routing";
    const onAdd = () => openAddProviderWizard(refreshHub, wizardOptions);
    const addProvider = el("button", {
      type: "button", class: "btn primary", id: "models-add-provider-btn",
      on: { click: onAdd },
    }, icon("plus"), "Add an account");
    const onTransfer = () => transferSetup(async () => { await refreshConnectionAccounts(); refreshHub(true); }, onPluginSetup, onAdd);

    const page = el(
      "div",
      { class: "view models-hub-view" },
      el(
        "div",
        { class: "page-head" },
        el(
          "div",
          { class: "page-head-main" },
          routing ? null : el("a", { class: "link models-up", href: "#/models" + (fromSetup ? "?from=setup" : ""), text: "‹ Models" }),
          el("h1", { class: "title", text: PAGE_TITLES[currentTab], tabindex: -1 }),
        ),
        el("div", { class: "page-head-actions" },
          fromSetup ? el("a", { class: "btn sm", href: "#/first-steps", text: "Back to setup" })
            : back ? el("a", { class: "btn sm", id: "models-back", href: back.href, text: back.text }) : null,
          routing || library ? nativeButton : null,
          local ? el("button", { type: "button", class: "btn primary", id: "local-add",
            on: { click: () => localView?.add() } }, icon("plus"), "Add local model") : routing ? addProvider : null),
      ),
    );

    const notices = el("div", { class: "models-notices" });
    paintNotices(notices, routing || library);
    page.append(notices);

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
      overview = { page, notices };
      const connections = connectionAccounts(modelsHubState.router);
      const profiles = agentProfiles(piSignIn, onUseModel);
      const signIns = signInGroups();
      paintFound = () => {
        const next = foundHere({ signIns: signIns.found, servers: servers(),
          keys: (modelsHubState.router?.env_keys || []).filter(key => !key.in_use),
          onKey: key => openAddProviderWizard(refreshHub, wizardOptions, { start: startFor(key) }), onServer: useServer });
        found.replaceWith(next);
        found = next;
      };
      let found = el("section");
      page.append(modelsOverview({
        ways: ways.node, signIns: profiles, services: connections, attention: [signIns.attention, accountsNeedingSignIn()], found,
        onVertex: () => vertexForm(refreshHub, wizardOptions),
        onRefresh: () => Promise.all([refreshConnectionAccounts(), refreshHub(true)]),
        onTransfer,
      }));
      paintFound();
    } else if (library) {
      const { router, presetsData, filters, routerError } = modelsHubState;
      page.append(router || presetsData ? modelLibrary({
        catalog: router?.catalog || presetsData?.catalog, connections: presetsData?.model_connections,
        filters, onChat: onUseModel, onRefresh: refreshHub, current: presetsData?.omp_work_preset, onAdd,
      }) : !routerError ? skeleton(4, "model library") : el("span"));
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
  // The page is drawn again when its lists are there. A form that opens before that would be lost.
  repairAccount(root, loading || currentTab !== "routing" ? "" : repair, onRepair);
  if (typeof window !== "undefined") {
    if (modelsChangedHandler) {
      window.removeEventListener("eva:models-changed", modelsChangedHandler);
    }
    modelsChangedHandler = (event) => {
      if (visitToken !== modelsVisitToken || !root.isConnected) return;
      refreshHub(true);
      const text = event?.detail?.message;
      if (text && ways && !ways.node.hidden) ways.say(text, Boolean(event.detail.warning));
    };
    window.addEventListener("eva:models-changed", modelsChangedHandler);
  }
  if (!local && typeof fetch === "function") {
    refreshHub(true);
  }
  // A scan of this computer's own ports. It must not hold up the rest of the page.
  if (currentTab === "routing" && typeof fetch === "function") {
    fetchLocalServers().then(report => {
      if (visitToken !== modelsVisitToken || !root.isConnected) return;
      modelsHubState.servers = report?.endpoints || [];
      paintFound();
    }).catch(() => { /* The page works without the scan. Local models has a Rescan button. */ });
  }
}
