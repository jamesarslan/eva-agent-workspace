// Models view: who answers, Eva's recommendation for this computer, and the catalog of local models.

import { clear, el, formatSize } from "./dom.js";
import { chip, empty, kv, mark, notice, panel, skeleton } from "./components.js";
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

// A plain way to Settings > Models Eva uses, in order (shown at Work and Build, like that panel).
function changeOrderLink(onOpenModelOrder) {
  const wrap = el(
    "p",
    { class: "who-answers-change" },
    el("a", {
      class: "link",
      href: "#/settings",
      id: "models-change-order",
      text: "Change the order",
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

function buildWhoAnswersPanel(lanesData, lanesUnavailable, { canChangeOrder = false, onOpenModelOrder } = {}) {
  const p = panel("Who answers");
  p.el.dataset.level = "chat";
  p.el.id = "models-who-answers";
  const tail = canChangeOrder ? changeOrderLink(onOpenModelOrder) : null;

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
          el("div", { class: "row-end" }, chip("Answering", "ok")),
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
            el("span", { class: "row-title", text: "No model is answering right now" }),
            el("span", {
              class: "row-meta",
              text: "Start a local model server or sign in to a model tool, then check Settings.",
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

function buildRecommendationPanel(recReport) {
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

  p.body.append(wrap);
  return p.el;
}

function buildModelsListPanel(modelsReport, hardwareReport, recReport) {
  const rawModels = Array.isArray(modelsReport && modelsReport.models) ? modelsReport.models : [];
  const grouped = groupAndFilterModels(rawModels, hardwareReport, recReport);
  const p = panel("Available models", { count: grouped.length });
  p.el.dataset.level = "work";
  if (!grouped.length) {
    p.body.append(empty("No compatible models listed for this computer"));
    return p.el;
  }

  const list = el("div", { class: "rows" });
  for (const m of grouped) {
    const sizeText = m.total_bytes > 0 ? formatSize(m.total_bytes) : "";
    const needsParts = [];
    if (typeof m.min_memory_gib === "number" && m.min_memory_gib > 0) {
      needsParts.push("Needs " + m.min_memory_gib + " GiB memory");
    }
    const backendsText = formatBackends(m.backends);
    if (backendsText) needsParts.push("Runs on " + backendsText);
    if (m.context) {
      needsParts.push(Math.round(m.context / 1024) + "k context");
    }

    const metaRow = el("div", { class: "model-meta-row" });
    if (sizeText) metaRow.append(el("span", { text: "Size: " + sizeText }));
    if (needsParts.length) metaRow.append(el("span", { text: needsParts.join(" · ") }));

    const fitText = fitLabel(m.fit);
    const fitChip = fitText ? chip(fitText, fitChipKind(m.fit)) : null;
    const diskChip = m.installed
      ? chip("On disk", "ok")
      : chip("Not on disk");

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
            fitChip,
          ),
          m.why ? el("span", { class: "row-meta", text: m.why }) : null,
          metaRow,
        ),
        el("div", { class: "row-end" }, diskChip),
      ),
    );
  }

  p.body.append(list);

  if (modelsReport && modelsReport.library) {
    const libHint = el("p", {
      class: "hint",
      text: "Local models folder: " + modelsReport.library,
    });
    libHint.dataset.level = "build";
    p.body.append(libHint);
  }

  return p.el;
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
    onOpenModelOrder,
    onRetry,
  },
) {
  clear(root);

  const page = el(
    "div",
    { class: "view" },
    el(
      "div",
      { class: "page-head" },
      el(
        "div",
        { class: "page-head-main" },
        el("h1", { class: "title", text: "Models", tabindex: -1 }),
        el("p", {
          class: "lede",
          text: "Manage model connections and see which local models fit this computer.",
        }),
      ),
    ),
  );

  page.append(agentProfiles(), connectionAccounts());
  if (loading && !recommendation && !models) {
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

  if (lanesData || lanesUnavailable || recommendation || models) {
    page.append(buildWhoAnswersPanel(lanesData, lanesUnavailable, { canChangeOrder, onOpenModelOrder }));
  }
  if (recommendation) page.append(buildRecommendationPanel(recommendation));
  if (models) page.append(buildModelsListPanel(models, hardware, recommendation));

  root.append(page);
}
