// Unified Models hub (#/models?tab=routing|agents|local):
// - Tab 1: Default model & unified routing (accounts + API/local routes), guided sign-in wizard, accounts.
// - Tab 2: Coding agents & per-machine defaults + install batteries.
// - Tab 3: Local models & inference engine manager (install/update engine, start/stop server, download/remove models).

import { clear, el, formatSize } from "./dom.js";
import {
  chip,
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
  authorizeModelConnection,
  cancelLocalModelDownload,
  completeModelConnection,
  deleteLocalModel,
  deleteModelRouterProvider,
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
  installLocalEngine,
  relayOAuthCallback,
  saveHarnessDefault,
  setModelRouterDefault,
  startLocalServer,
  stopLocalServer,
} from "./api.js";
import { plainLaneKind } from "./view-settings.js";
import { agentProfiles } from "./agent-profiles.js";
import { connectionAccounts } from "./connection-accounts.js";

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
  lastEngineJob: null,
};

export function stopModels() {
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
}

function extractOAuthCode(raw) {
  const txt = String(raw || "").trim();
  if (!txt) return "";
  if (txt.includes("://")) {
    try {
      const parsed = new URL(txt);
      return (parsed.searchParams.get("code") || "").trim();
    } catch (_err) {
      return "";
    }
  }
  return txt;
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
      text: "Reorder fallback priority",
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

function openAddProviderWizard(refreshHost) {
  let providerChoice = "codex";
  const providers = [
    { id: "codex", title: "ChatGPT / Codex", sub: "Sign in with your ChatGPT account via CLI", kind: "cli", preset: "codex" },
    { id: "claude", title: "Claude Code", sub: "Sign in with your Anthropic Claude subscription", kind: "cli", preset: "claude" },
    { id: "omp", title: "Google Vertex / Oh-My-Pi", sub: "Sign in with Vertex AI or Gemini CLI", kind: "cli", preset: "omp" },
    { id: "openrouter", title: "OpenRouter API", sub: "Connect OpenRouter with a single API key", kind: "api" },
    { id: "openai_compat", title: "OpenAI-compatible server", sub: "Connect Ollama, LM Studio, or any local/remote URL", kind: "api" },
    { id: "local_gguf", title: "Local GGUF Model", sub: "Download and run weights locally on this machine", kind: "local" },
  ];
  let routerSnap = null;
  let wizardHandle = null;

  wizardHandle = stepWizardDialog({
    id: "models-add-wizard",
    title: "Add account or model provider",
    subtitle: "Connect a subscription, API connection, or local runtime step by step.",
    steps: [
      {
        title: "Choose provider",
        nextLabel: "Next",
        render: () => {
          const grid = el("div", { class: "wizard-provider-grid" });
          const renderCards = () => {
            clear(grid);
            for (const p of providers) {
              const selected = providerChoice === p.id;
              grid.append(
                el(
                  "button",
                  {
                    type: "button",
                    class: "choice-card" + (selected ? " is-selected" : ""),
                    attrs: { "aria-pressed": selected ? "true" : "false" },
                    on: {
                      click: () => {
                        providerChoice = p.id;
                        renderCards();
                      },
                    },
                  },
                  el("div", { class: "choice-card-title", text: p.title }),
                  el("div", { class: "choice-card-desc", text: p.sub }),
                ),
              );
            }
          };
          renderCards();
          return grid;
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
        nextLabel: "Check available routes",
        render: () => {
          const picked = providers.find((p) => p.id === providerChoice) || providers[0];
          const wrap = el("div", { class: "wizard-step-body" });
          if (picked.kind === "cli") {
            let relayUrl = "";
            let relayBusy = false;
            let relayMsg = "";
            let relayErr = "";
            const relayStatus = el("div", { class: "wizard-relay-status" });
            const relayInput = el("input", {
              type: "url",
              id: "wizard-oauth-relay-url",
              placeholder: "Paste callback URL (localhost port with ?code=...&state=...)",
              attrs: { "aria-label": "OAuth redirect callback URL" },
              on: { input: (ev) => { relayUrl = ev.target.value; } },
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
                  if (relayBusy || !relayUrl.trim()) return;
                  relayBusy = true;
                  relayErr = "";
                  relayMsg = "";
                  relayBtn.disabled = true;
                  relayBtn.textContent = "Delivering…";
                  paintRelayStatus();
                  try {
                    const res = await relayOAuthCallback(relayUrl);
                    relayMsg = (res && res.message) || "Delivered OAuth callback to local listener.";
                  } catch (err) {
                    relayErr = (err && err.message) || "Could not deliver callback link to localhost listener.";
                  } finally {
                    relayBusy = false;
                    relayBtn.disabled = false;
                    relayBtn.textContent = "Deliver callback link";
                    paintRelayStatus();
                  }
                },
              },
            });

            wrap.append(
              notice(
                "info",
                "Eva keeps vendor sign-ins inside their own CLI tools and never copies or reads your credentials.",
              ),
              el("p", {
                class: "muted",
                text: "Desktop: click Open Agent Sign-in. Headless/SSH: run an omp login command in Terminal and paste the final localhost redirect link below.",
              }),
              el(
                "div",
                { class: "actions" },
                el("button", {
                  type: "button",
                  class: "btn primary",
                  text: "Open Agent Sign-in",
                  on: {
                    click: () => {
                      wizardHandle?.close();
                      const btn = document.querySelector("#agent-profiles .panel-actions button");
                      if (btn) btn.click();
                    },
                  },
                }),
                el("a", {
                  class: "btn",
                  href: "#/terminal",
                  text: "Open Terminal (omp login)",
                  on: { click: () => wizardHandle?.close() },
                }),
              ),
              el(
                "div",
                { class: "field" },
                el("label", { attrs: { for: "wizard-oauth-relay-url" }, text: "Headless OAuth callback link relay" }),
                el("div", { class: "proj-inline" }, relayInput, relayBtn),
              ),
              relayStatus,
            );
          } else {
            let authMode = "api_key";
            let labelVal = picked.id === "openrouter" ? "OpenRouter · DeepSeek v4.1 Flash" : "OpenAI-compatible server";
            let apiKeyVal = "";
            let modelVal = picked.id === "openrouter" ? "deepseek/deepseek-v4.1-flash-1214" : "";
            let effortVal = picked.id === "openrouter" ? "max" : "auto";
            let baseUrlVal = "";
            let setDefVal = true;
            let busy = false;
            let errText = "";
            let okText = "";
            let pkceReqId = "";
            let pkceUrl = "";
            let pkceCodeRaw = "";

            const modeBar = el("div", { class: "segmented", attrs: { role: "group", "aria-label": "Connection method" } });
            const pane = el("div", { class: "wizard-step-body" });

            const renderPane = () => {
              clear(modeBar);
              clear(pane);
              if (picked.id === "openrouter") {
                modeBar.append(
                  el("button", {
                    type: "button",
                    class: "seg-btn",
                    text: "API Key (All Agents)",
                    attrs: { "aria-pressed": String(authMode === "api_key") },
                    on: { click: () => { authMode = "api_key"; errText = ""; okText = ""; renderPane(); } },
                  }),
                  el("button", {
                    type: "button",
                    class: "seg-btn",
                    text: "Browser OAuth / Link Paste",
                    attrs: { "aria-pressed": String(authMode === "oauth") },
                    on: { click: () => { authMode = "oauth"; errText = ""; okText = ""; renderPane(); } },
                  }),
                );
                pane.append(modeBar);
              }
              if (errText) pane.append(notice("danger", errText));
              else if (okText) pane.append(notice("ok", okText));

              if (authMode === "oauth") {
                pane.append(
                  notice(
                    "info",
                    "Start OpenRouter sign-in on any device, then paste either the authorization code or full redirect callback link.",
                  ),
                  el("div", { class: "actions" },
                    el("button", {
                      type: "button",
                      class: "btn primary sm",
                      disabled: busy,
                      text: busy ? "Starting…" : "Start OpenRouter sign-in",
                      on: {
                        click: async () => {
                          busy = true;
                          errText = "";
                          renderPane();
                          try {
                            const res = await authorizeModelConnection({ label: labelVal.trim() || "OpenRouter" });
                            pkceReqId = res?.request_id || "";
                            pkceUrl = res?.url || "";
                            okText = pkceUrl ? "Sign-in link ready. Open it, authorize, then paste the callback link or code below." : "Started sign-in.";
                          } catch (err) {
                            errText = (err && err.message) || "Could not start OpenRouter OAuth.";
                          } finally {
                            busy = false;
                            renderPane();
                          }
                        },
                      },
                    }),
                  ),
                  pkceUrl
                    ? el("p", { class: "hint" },
                        el("a", { class: "link", href: pkceUrl, text: pkceUrl, attrs: { target: "_blank", rel: "noopener noreferrer" } }))
                    : null,
                  pkceReqId
                    ? el("div", { class: "field" },
                        el("label", { attrs: { for: "wizard-pkce-code" }, text: "Authorization code or pasted callback URL" }),
                        el("div", { class: "proj-inline" },
                          el("input", {
                            type: "text",
                            id: "wizard-pkce-code",
                            value: pkceCodeRaw,
                            placeholder: "Paste callback URL or code…",
                            on: { input: (ev) => { pkceCodeRaw = ev.target.value; } },
                          }),
                          el("button", {
                            type: "button",
                            class: "btn sm primary",
                            disabled: busy,
                            text: "Complete sign-in",
                            on: {
                              click: async () => {
                                const code = extractOAuthCode(pkceCodeRaw);
                                if (!code) {
                                  errText = "Paste the authorization code or callback URL first.";
                                  renderPane();
                                  return;
                                }
                                busy = true;
                                errText = "";
                                renderPane();
                                try {
                                  await completeModelConnection(pkceReqId, code);
                                  okText = "Connected OpenRouter via OAuth.";
                                  routerSnap = await fetchModelRouter().catch(() => null);
                                  if (refreshHost) refreshHost(true);
                                } catch (err) {
                                  errText = (err && err.message) || "OpenRouter sign-in failed.";
                                } finally {
                                  busy = false;
                                  renderPane();
                                }
                              },
                            },
                          }),
                        ),
                      )
                    : null,
                );
                return;
              }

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
                  { value: "max", label: "Max" },
                ],
                onChange: (v) => { effortVal = v; },
              });

              pane.append(
                notice(
                  "info",
                  "Your API key goes straight to Eva’s credential vault (never stored in SQLite or config files) and configures a shared model route across installed coding agents.",
                ),
                el("div", { class: "field" },
                  el("label", { attrs: { for: "wizard-provider-label" }, text: "Display name" }),
                  el("input", {
                    type: "text",
                    id: "wizard-provider-label",
                    value: labelVal,
                    placeholder: "e.g. OpenRouter · DeepSeek",
                    on: { input: (ev) => { labelVal = ev.target.value; } },
                  }),
                ),
                el("div", { class: "field" },
                  el("label", { attrs: { for: "wizard-provider-key" }, text: "API key" }),
                  el("input", {
                    type: "password",
                    id: "wizard-provider-key",
                    value: apiKeyVal,
                    placeholder: picked.id === "openrouter" ? "sk-or-v1-..." : "API key or token",
                    attrs: { autocomplete: "off" },
                    on: { input: (ev) => { apiKeyVal = ev.target.value; } },
                  }),
                ),
                picked.id === "openai_compat"
                  ? el("div", { class: "field" },
                      el("label", { attrs: { for: "wizard-provider-url" }, text: "Base URL" }),
                      el("input", {
                        type: "url",
                        id: "wizard-provider-url",
                        value: baseUrlVal,
                        placeholder: "127.0.0.1:11434/v1 (or full endpoint URL)",
                        on: { input: (ev) => { baseUrlVal = ev.target.value; } },
                      }),
                    )
                  : null,
                el("div", { class: "field" },
                  el("label", { attrs: { for: "wizard-provider-model" }, text: "Model ID" }),
                  el("input", {
                    type: "text",
                    id: "wizard-provider-model",
                    value: modelVal,
                    placeholder: "deepseek/deepseek-v4.1-flash-1214",
                    on: { input: (ev) => { modelVal = ev.target.value; } },
                  }),
                ),
                el("div", { class: "field" },
                  el("label", { attrs: { for: "wizard-provider-effort" }, text: "Reasoning effort" }),
                  effortSel,
                ),
                el("label", { class: "memory-toggle-row" },
                  el("input", {
                    type: "checkbox",
                    id: "wizard-provider-apply-all",
                    checked: setDefVal,
                    on: { change: (ev) => { setDefVal = Boolean(ev.target.checked); } },
                  }),
                  el("span", { class: "memory-toggle-copy" },
                    el("span", { class: "memory-toggle-title", text: "Set as active default across all coding agents" }),
                    el("span", { class: "memory-toggle-desc", text: "Applies this model preset across Eva Native, OMP, FreeHand, Codex, Claude Code, and Antigravity." }),
                  ),
                ),
                el("div", { class: "actions" },
                  el("button", {
                    type: "button",
                    class: "btn primary",
                    id: "wizard-provider-save-btn",
                    disabled: busy,
                    text: busy ? "Saving…" : "Save & connect",
                    on: {
                      click: async () => {
                        if (!labelVal.trim() || !modelVal.trim() || !apiKeyVal.trim()) {
                          errText = "Display name, model ID, and API key are required.";
                          renderPane();
                          return;
                        }
                        busy = true;
                        errText = "";
                        okText = "";
                        renderPane();
                        try {
                          const saved = await addModelRouterProvider({
                            label: labelVal.trim(),
                            provider: picked.id,
                            base_url: baseUrlVal.trim(),
                            api_key: apiKeyVal.trim(),
                            model: modelVal.trim(),
                            reasoning_effort: effortVal,
                            set_default: setDefVal,
                            apply_to_all_agents: setDefVal,
                          });
                          apiKeyVal = "";
                          okText = "Saved " + (saved?.label || labelVal) + " (" + (saved?.preset_id || modelVal) + ").";
                          routerSnap = await fetchModelRouter().catch(() => null);
                          if (refreshHost) refreshHost(true);
                        } catch (err) {
                          errText = (err && err.message) || "Could not save provider.";
                        } finally {
                          busy = false;
                          renderPane();
                        }
                      },
                    },
                  }),
                ),
              );
            };

            renderPane();
            wrap.append(pane);
          }
          return wrap;
        },
        onNext: async () => {
          routerSnap = await fetchModelRouter().catch(() => null);
          return true;
        },
      },
      {
        title: "Set default",
        nextLabel: "Finish",
        render: () => {
          const box = el("div", { class: "wizard-step-body" });
          const routes = Array.isArray(routerSnap?.routes) ? routerSnap.routes : [];
          if (!routes.length) {
            box.append(
              empty("No active routes discovered yet", {
                detail: "Finish signing in or adding your API account, then select Set as default on Routing & Accounts.",
              }),
            );
            return box;
          }
          const list = el("div", { class: "rows" });
          for (const r of routes) {
            const isDef = Boolean(r.active || r.preferred);
            list.append(
              el(
                "div",
                { class: "row" },
                mark(r.ready || r.reachable ? "ok" : "idle"),
                el(
                  "div",
                  { class: "row-main" },
                  el("span", { class: "row-title", text: r.label || r.id }),
                  el("span", {
                    class: "row-meta",
                    text: [r.kind === "vendor_profile" ? "Signed-in account" : "Model route", r.model || ""]
                      .filter(Boolean)
                      .join(" · "),
                  }),
                ),
                el(
                  "div",
                  { class: "row-end" },
                  isDef
                    ? chip("Default", "ok")
                    : el("button", {
                        type: "button",
                        class: "btn sm",
                        text: "Set as default",
                        on: {
                          click: async () => {
                            await setModelRouterDefault({ kind: r.kind, id: r.id }).catch(() => null);
                            wizardHandle?.close();
                            if (refreshHost) refreshHost();
                          },
                        },
                      }),
                ),
              ),
            );
          }
          box.append(list);
          return box;
        },
      },
    ],
  });
}

function buildDefaultRouterPanel(lanesData, lanesUnavailable, { canChangeOrder = false, onOpenModelOrder, onRefresh } = {}) {
  const p = panel("Default model & routing", {
    actions: [
      el("button", {
        type: "button",
        class: "btn sm primary",
        id: "models-add-provider-btn",
        text: "+ Add account or provider",
        on: { click: () => openAddProviderWizard(onRefresh) },
      }),
    ],
  });
  p.el.dataset.level = "chat";
  p.el.id = "models-who-answers";
  const tail = canChangeOrder ? changeOrderLink(onOpenModelOrder) : null;

  const router = modelsHubState.router;
  if (router && ((Array.isArray(router.routes) && router.routes.length) || router.active_default)) {
    const routesList = Array.isArray(router.routes) ? router.routes : [];
    const active =
      (router.active_default
        ? routesList.find((r) => r.kind === router.active_default.kind && r.id === router.active_default.id) ||
          router.active_default
        : null) ||
      routesList.find((r) => r.active || r.preferred) ||
      routesList.find((r) => r.ready || r.reachable) ||
      routesList[0];
    if (active) {
      const scopeNote =
        active.kind === "vendor_profile" && active.agent
          ? "Applies to " + active.agent.toUpperCase() + " (native sign-in)"
          : "Shared across coding agents";
      const modelLabel = active.model_display || active.model || "";
      const meta = [
        active.kind === "vendor_profile" ? "Signed-in account" : plainLaneKind(active.provider || active.kind),
        modelLabel ? "Model: " + modelLabel : "",
        scopeNote,
      ]
        .filter(Boolean)
        .join(" · ");
      p.body.append(
        el(
          "div",
          { class: "rows models-active-summary" },
          el(
            "div",
            { class: "row" },
            mark(active.ready !== false ? "ok" : "warn"),
            el(
              "div",
              { class: "row-main" },
              el("span", { class: "row-title", text: active.label || active.id }),
              el("span", { class: "row-meta", text: meta }),
            ),
            el("div", { class: "row-end" }, chip("Active default", "ok")),
          ),
        ),
      );
    }

    const list = el("div", { class: "rows models-router-list" });
    for (const r of routesList) {
      const isDef = Boolean(
        r.active ||
          r.preferred ||
          (router.active_default && router.active_default.kind === r.kind && router.active_default.id === r.id),
      );
      const kindLabel =
        r.kind === "vendor_profile"
          ? "Account"
          : r.kind === "shared_provider"
            ? "Shared provider"
            : "Model route";
      const kindChip = chip(kindLabel, r.kind === "vendor_profile" ? "accent" : r.kind === "shared_provider" ? "ok" : "");
      const statusChip = r.ready || r.reachable ? chip("Ready", "ok") : chip("Needs check", "warn");
      const setBtn = !isDef
        ? el("button", {
            type: "button",
            class: "btn sm",
            disabled: modelsHubState.busyAction === "default:" + r.id,
            text: modelsHubState.busyAction === "default:" + r.id ? "Saving…" : "Set as default",
            on: {
              click: async () => {
                modelsHubState.busyAction = "default:" + r.id;
                modelsHubState.actionError = "";
                if (onRefresh) onRefresh(false);
                try {
                  await setModelRouterDefault({ kind: r.kind, id: r.id });
                  modelsHubState.router = await fetchModelRouter();
                  modelsHubState.actionNotice = "Default updated to " + (r.label || r.id) + ".";
                } catch (err) {
                  modelsHubState.actionError = (err && err.message) || "Could not update default.";
                } finally {
                  modelsHubState.busyAction = "";
                  if (onRefresh) onRefresh(false);
                }
              },
            },
          })
        : chip("Default", "ok");
      const removeBtn =
        r.kind === "shared_provider"
          ? el("button", {
              type: "button",
              class: "btn sm quiet",
              disabled: modelsHubState.busyAction === "delete:" + r.id,
              text: "Remove",
              on: {
                click: async () => {
                  modelsHubState.busyAction = "delete:" + r.id;
                  modelsHubState.actionError = "";
                  if (onRefresh) onRefresh(false);
                  try {
                    await deleteModelRouterProvider(r.id);
                    modelsHubState.router = await fetchModelRouter();
                    modelsHubState.actionNotice = "Removed " + (r.label || r.id) + ".";
                  } catch (err) {
                    modelsHubState.actionError = (err && err.message) || "Could not remove provider.";
                  } finally {
                    modelsHubState.busyAction = "";
                    if (onRefresh) onRefresh(false);
                  }
                },
              },
            })
          : null;

      const shownModel = r.model_display || r.model || "";
      list.append(
        el(
          "div",
          { class: "row" },
          mark(r.ready || r.reachable ? "ok" : "idle"),
          el(
            "div",
            { class: "row-main" },
            el(
              "div",
              { class: "rec-pick-head" },
              el("span", { class: "row-title", text: r.label || r.id }),
              kindChip,
            ),
            el("span", {
              class: "row-meta",
              text: [shownModel ? "Model: " + shownModel : "", r.agent ? "Agent: " + r.agent : "", r.detail || ""]
                .filter(Boolean)
                .join(" · "),
            }),
          ),
          el("div", { class: "row-end" }, statusChip, setBtn, removeBtn),
        ),
      );
    }
    p.body.append(
      el("h3", { class: "models-subhead", text: "Unified routing order" }),
      list,
    );
    if (tail) p.body.append(tail);
    return p.el;
  }

  if (lanesUnavailable) {
    p.body.append(empty("Model status is not available on this server"));
    if (tail) p.body.append(tail);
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

  if (tail) p.body.append(tail);
  return p.el;
}

function buildCompactLocalSummaryCard(recReport) {
  const p = panel("Suggested for this computer");
  p.el.dataset.level = "chat";
  const rec = recReport && recReport.recommendation;
  const wrap = el("div", { class: "rec-card" });
  if (rec && rec.pick) {
    const fit = rec.pick.sizing && rec.pick.sizing.fit ? fitLabel(rec.pick.sizing.fit) : "";
    wrap.append(
      el(
        "div",
        { class: "rec-pick-head" },
        el("span", { class: "rec-pick-name", text: rec.pick.label || rec.pick.model || rec.pick.id }),
        fit ? chip(fit, fitChipKind(rec.pick.sizing.fit)) : null,
      ),
      rec.reason ? el("p", { class: "rec-reason", text: rec.reason }) : null,
    );
  } else {
    wrap.append(el("p", { class: "rec-reason", text: "Install or start a local model server on this computer." }));
  }
  wrap.append(
    el(
      "div",
      { class: "actions" },
      el("a", {
        class: "btn sm",
        href: "#/models?tab=local",
        text: "Manage local models & engine →",
      }),
    ),
  );
  p.body.append(wrap);
  return p.el;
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

function buildAgentsDefaultsTab(onRefresh) {
  const frag = document.createDocumentFragment();
  const data = modelsHubState.defaultsData;
  const machinesList = [
    { id: "local", label: "This computer" },
    ...((modelsHubState.machinesData?.machines || data?.machines || []).map((m) => ({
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

  const p = panel("Coding agents & defaults", {
    actions: [
      el("button", {
        type: "button",
        class: "btn sm primary",
        id: "models-install-batteries-btn",
        disabled: modelsHubState.busyAction === "batteries",
        text: modelsHubState.busyAction === "batteries" ? "Installing…" : "Install agent batteries",
        on: {
          click: async () => {
            modelsHubState.busyAction = "batteries";
            modelsHubState.actionError = "";
            onRefresh(false);
            try {
              const res = await installHarnessBatteries({});
              modelsHubState.batteriesResult = res;
              modelsHubState.actionNotice = "Installed agent skills, hooks, and MCP config.";
            } catch (err) {
              modelsHubState.actionError = (err && err.message) || "Could not install agent batteries.";
            } finally {
              modelsHubState.busyAction = "";
              onRefresh(false);
            }
          },
        },
      }),
    ],
  });
  p.body.append(
    el("p", {
      class: "muted",
      text: "Choose default models and accounts for each coding agent on this computer or paired SSH machines.",
    }),
    notice(
      "info",
      "Shared API, OpenRouter, Vertex, and local routes work across all coding agents. Native subscriptions (such as ChatGPT in Codex) apply only to that agent.",
    ),
    machinePills,
  );

  const savedForMachine =
    (data && data.defaults && data.defaults[modelsHubState.selectedMachine]) || {};
  const routes = Array.isArray(modelsHubState.router?.routes) ? modelsHubState.router.routes : [];
  const discoveredPresets = Array.isArray(modelsHubState.presetsData?.presets)
    ? modelsHubState.presetsData.presets
    : [];

  const choicesForAgent = (agentId) => {
    const out = [{ value: "", label: "Agent built-in default" }];
    const seen = new Set([""]);
    for (const r of routes) {
      if (Array.isArray(r.compatible_harnesses) && !r.compatible_harnesses.includes(agentId)) {
        continue;
      }
      const val = r.preset_id || r.model || (r.kind === "lane" ? r.id : "");
      if (!val || val === "Agent default" || seen.has(val)) continue;
      seen.add(val);
      out.push({
        value: val,
        label: r.label + (val && r.label !== val ? " (" + val + ")" : ""),
      });
    }
    for (const pr of discoveredPresets) {
      if (pr.harness && pr.harness !== agentId && pr.source !== "shared_provider") continue;
      const val = pr.name || pr.id || "";
      if (!val || val === "default" || seen.has(val)) continue;
      seen.add(val);
      out.push({ value: val, label: pr.label || val });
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
  for (const agent of agentDefs) {
    const cur = savedForMachine[agent.id] || {};
    let draftModel = cur.default_model || "";
    const modelChoices = choicesForAgent(agent.id);
    const modelSel = customSelect({
      id: "agent-default-" + agent.id,
      ariaLabel: "Default model for " + agent.label,
      compact: true,
      value: draftModel,
      options: modelChoices.some((c) => c.value === draftModel)
        ? modelChoices
        : [...modelChoices, { value: draftModel, label: draftModel }],
      onChange: (v) => {
        draftModel = v;
      },
    });
    const saveBtn = el("button", {
      type: "button",
      class: "btn sm",
      disabled: modelsHubState.busyAction === "save:" + agent.id,
      text: modelsHubState.busyAction === "save:" + agent.id ? "Saving…" : "Save",
      on: {
        click: async () => {
          modelsHubState.busyAction = "save:" + agent.id;
          modelsHubState.actionError = "";
          onRefresh(false);
          try {
            const res = await saveHarnessDefault({
              machine: modelsHubState.selectedMachine,
              harness: agent.id,
              default_model: draftModel,
              default_preset: cur.default_preset || "",
              default_account: cur.default_account || "",
            });
            modelsHubState.defaultsData = { ...modelsHubState.defaultsData, ...res };
            modelsHubState.actionNotice = "Saved default for " + agent.label + " on " + modelsHubState.selectedMachine + ".";
          } catch (err) {
            modelsHubState.actionError = (err && err.message) || "Could not save agent default.";
          } finally {
            modelsHubState.busyAction = "";
            onRefresh(false);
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
            text: cur.default_model ? "Default model: " + cur.default_model : "Using agent default",
          }),
        ),
        el("div", { class: "row-end models-agent-controls" }, modelSel, saveBtn),
      ),
    );
  }
  p.body.append(rows);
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
    activeTab = "routing",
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
        window.location.hash = tab === "routing" ? "#/models" : "#/models?tab=" + tab;
      },
    });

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
          el("p", {
            class: "lede",
            text: "Manage accounts, model routing, coding agent defaults, and local models.",
          }),
        ),
        el("div", { class: "page-head-actions" }, tabs),
      ),
    );

    if (modelsHubState.actionError) {
      page.append(notice("danger", modelsHubState.actionError));
    } else if (modelsHubState.actionNotice) {
      page.append(notice("ok", modelsHubState.actionNotice));
    }

    if (loading && !recommendation && !models && !modelsHubState.router) {
      if (currentTab === "routing") {
        page.append(agentProfiles(), connectionAccounts());
      }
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

    if (currentTab === "routing") {
      if (lanesData || lanesUnavailable || recommendation || models || modelsHubState.router) {
        page.append(
          buildDefaultRouterPanel(lanesData, lanesUnavailable, {
            canChangeOrder,
            onOpenModelOrder,
            onRefresh: refreshHub,
          }),
        );
      }
      page.append(agentProfiles(), connectionAccounts());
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
