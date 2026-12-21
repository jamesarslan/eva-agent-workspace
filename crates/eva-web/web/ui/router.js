// Hash router, the three spaces (Chat, Work, Build), how many tools the side bar shows,
// aria-current sync, heading focus management, and announcements.

import { $, announce } from "./dom.js";

// Build stays available from the switcher and the Automation group.
export const SPACES = [
  {
    id: "chat",
    label: "Chat",
    route: "chat",
    href: "#/",
    description: "Talk with Eva. Quick questions and small jobs, kept in Eva's own folder.",
  },
  {
    id: "work",
    label: "Work",
    route: "work",
    href: "#/work",
    description: "Coding sessions that run in your projects, even when this page is closed.",
  },
  {
    id: "build",
    label: "Build",
    route: "factories",
    href: "#/factories",
    description: "Larger builds that a team of agents plans, checks and proves.",
  },
];

export function spaceForRoute(routeName) {
  if (routeName === "chat") return "chat";
  if (routeName === "work") return "work";
  if (routeName === "factories") return "build";
  return "";
}

// How many tools the side bar shows (Settings, "How much to show"). The ids are kept for saved
// choices; the names no longer reuse the space names, so nobody mixes them up.
export const LEVELS = ["chat", "work", "build"];

export const LEVEL_META = {
  chat: {
    id: "chat",
    label: "Essentials",
    description: "Chat, Work, Models, Plugins, Machines and Settings. Build and Watch are in Automation.",
    next: "work",
    nextTitle: "Show more tools?",
    nextExplanation:
      "This adds Runs, Session history, Routines, Packs, This computer, and Terminal to Tools & System, plus the full list of available models, the order Eva tries her models in, and who does the work for new runs.",
  },
  work: {
    id: "work",
    label: "All tools",
    description: "Every tool: runs, routines, plugins, packs, other computers, and the order of her models.",
    next: "build",
    nextTitle: "Show folder details?",
    nextExplanation:
      "This adds raw paths and folder details in Models.",
  },
  build: {
    id: "build",
    label: "Everything",
    description: "All tools, including raw paths and folder details.",
    next: "",
    nextTitle: "",
    nextExplanation: "",
  },
};

export const ROUTE_MIN_LEVEL = {
  today: "chat",
  "first-steps": "chat",
  chat: "chat",
  work: "chat",
  "watch-factory": "chat",
  factories: "chat",
  templates: "chat",
  models: "chat",
  agents: "chat",
  library: "chat",
  connections: "chat",
  usage: "chat",
  market: "chat",
  settings: "chat",
  runs: "work",
  "run-detail": "work",
  sessions: "work",
  routines: "work",
  packs: "work",
  plugins: "chat",
  machines: "chat",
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
  if (parts[0] === "watch-factory") return { name: "watch-factory", params: queryParams };
  if (parts[0] === "work") {
    if (parts[1] === "s" && parts[2]) {
      return { name: "work", params: { ...queryParams, session: decodeURIComponent(parts[2]) } };
    }
    if (parts[1] === "p" && parts[2]) {
      return { name: "work", params: { ...queryParams, project: decodeURIComponent(parts[2]) } };
    }
    return { name: "work", params: queryParams };
  }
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
  const known = new Set(["today", "first-steps", "chat", "agents", "connections", "usage", "market", "library", "templates", "sessions", "routines", "computer", "models", "packs", "machines", "plugins", "settings", "terminal"]);
  if (known.has(parts[0])) {
    return { name: parts[0], params: queryParams };
  }
  return { name: "chat", params: queryParams };
}

export function navKeyForRoute(routeName) {
  if (routeName === "run-detail") return "runs";
  if (routeName === "usage") return "settings";
  return routeName;
}

export function syncNavCurrent(routeName) {
  const key = navKeyForRoute(routeName);
  for (const node of document.querySelectorAll("[data-route]")) {
    if (node.dataset.route === key) {
      const group = node.closest("details.rail-system");
      if (!node.hasAttribute("aria-current")) {
        if (group) group.open = true;
        const sections = node.closest(".rail-sections");
        if (sections) requestAnimationFrame(() => {
          if (!node.hasAttribute("aria-current") || !node.getClientRects().length ||
              sections.scrollHeight <= sections.clientHeight) return;
          const rail = sections.getBoundingClientRect();
          const item = node.getBoundingClientRect();
          if (item.top < rail.top || item.bottom > rail.bottom) {
            sections.scrollTop += item.top - rail.top - (rail.height - item.height) / 2;
          }
        });
      }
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
