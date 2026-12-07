// Hash router, three-level visibility rules, aria-current sync, heading focus management, and announcements.

import { $, announce } from "./dom.js";

export const LEVELS = ["chat", "work", "build"];

export const LEVEL_META = {
  chat: {
    id: "chat",
    label: "Chat",
    description: "Talk with a model. Nothing else in the way.",
    next: "work",
    nextTitle: "Show Work views?",
    nextExplanation:
      "This adds Runs, Routines, Factories, Packs, Plugins, Machines, and This computer to the side bar, plus the full list of available models, the order Eva tries her models in, and who does the work for new runs.",
  },
  work: {
    id: "work",
    label: "Work",
    description: "Let Eva do things: routines, runs on code, plugins, packs, other computers, and the order of her models.",
    next: "build",
    nextTitle: "Show Build settings?",
    nextExplanation:
      "This adds raw paths and folder details in Models.",
  },
  build: {
    id: "build",
    label: "Build",
    description: "Everything, including raw paths and folder details.",
    next: "",
    nextTitle: "",
    nextExplanation: "",
  },
};

export const ROUTE_MIN_LEVEL = {
  "first-steps": "chat",
  chat: "chat",
  templates: "chat",
  models: "chat",
  settings: "chat",
  runs: "work",
  "run-detail": "work",
  sessions: "work",
  routines: "work",
  factories: "work",
  packs: "work",
  plugins: "work",
  machines: "work",
  computer: "work",
  terminal: "work",
};

export function normalizeLevel(raw) {
  const val = String(raw || "").trim().toLowerCase();
  return LEVELS.includes(val) ? val : "chat";
}

export function levelRank(level) {
  return LEVELS.indexOf(normalizeLevel(level));
}

export function isLevelVisible(minLevel, currentLevel) {
  return levelRank(currentLevel) >= levelRank(minLevel);
}

export function routeMinLevel(routeName) {
  return ROUTE_MIN_LEVEL[routeName] || "chat";
}

export function nextLevelFor(currentLevel) {
  const meta = LEVEL_META[normalizeLevel(currentLevel)];
  return meta ? meta.next : "";
}

export function applyLevelVisibility(root, currentLevel) {
  if (!root) return;
  const cur = normalizeLevel(currentLevel);
  for (const node of root.querySelectorAll("[data-level]")) {
    node.hidden = !isLevelVisible(node.dataset.level, cur);
  }
}
export function parseHash(rawHash) {
  const clean = String(rawHash || "").replace(/^#/, "").replace(/^\/+/, "");
  if (!clean) return { name: "chat", params: {} };
  const qIdx = clean.indexOf("?");
  const pathPart = qIdx === -1 ? clean : clean.slice(0, qIdx);
  const queryPart = qIdx === -1 ? "" : clean.slice(qIdx + 1);
  const queryParams = {};
  if (queryPart) {
    const sp = new URLSearchParams(queryPart);
    for (const [k, v] of sp.entries()) {
      queryParams[k] = v;
    }
  }
  const parts = pathPart.split("/").filter(Boolean);
  if (!parts.length) return { name: "chat", params: queryParams };
  if (parts[0] === "runs") {
    if (parts[1]) {
      return { name: "run-detail", params: { ...queryParams, id: decodeURIComponent(parts[1]) } };
    }
    return { name: "runs", params: queryParams };
  }
  if (parts[0] === "sessions") {
    if (parts[1]) {
      return { name: "sessions", params: { ...queryParams, id: decodeURIComponent(parts[1]) } };
    }
    return { name: "sessions", params: queryParams };
  }
  if (parts[0] === "factories") {
    if (parts[1]) {
      return { name: "factories", params: { ...queryParams, name: decodeURIComponent(parts[1]) } };
    }
    return { name: "factories", params: queryParams };
  }
  if (parts[0] === "templates") {
    if (parts[1]) {
      return { name: "templates", params: { ...queryParams, id: decodeURIComponent(parts[1]) } };
    }
    return { name: "templates", params: queryParams };
  }
  const known = new Set(["first-steps", "chat", "templates", "sessions", "routines", "computer", "models", "packs", "machines", "plugins", "settings", "terminal"]);
  if (known.has(parts[0])) {
    return { name: parts[0], params: queryParams };
  }
  return { name: "chat", params: queryParams };
}

export function navKeyForRoute(routeName) {
  if (routeName === "run-detail") return "runs";
  return routeName;
}

export function syncNavCurrent(routeName) {
  const key = navKeyForRoute(routeName);
  for (const node of document.querySelectorAll("[data-route]")) {
    if (node.dataset.route === key) {
      node.setAttribute("aria-current", "page");
    } else {
      node.removeAttribute("aria-current");
    }
  }
}

export function updatePageChrome(title, section = title) {
  const headerTitle = $("header-title");
  if (headerTitle) headerTitle.textContent = title;
  const headerSection = $("header-section");
  if (headerSection) headerSection.textContent = section || title;
  document.title = title + " · Eva";
  announce(title);
}

export function focusHeading(container) {
  if (!container) return;
  const h1 = container.querySelector("h1");
  if (h1) {
    if (!h1.hasAttribute("tabindex")) h1.tabIndex = -1;
    h1.focus({ preventScroll: true });
  }
}
