// Hash router, the three spaces (Chat, Work, Build), how much detail pages show,
// aria-current sync, heading focus management, and announcements.

import { $, announce } from "./dom.js";
import { pageTitle } from "./visit.js";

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

// How much detail Models, Templates, Settings and Build show (Settings, "How much to show").
// The ids are kept for saved choices. Every page stays reachable at every level.
export const LEVELS = ["chat", "work", "build"];

export const LEVEL_META = {
  chat: {
    id: "chat",
    label: "Essentials",
    description: "The short version of Models, Templates and Settings.",
    next: "work",
    nextTitle: "Show all options?",
    nextExplanation:
      "This adds the full list of models, the order Eva tries them in, who does the work for new runs, and every template.",
  },
  work: {
    id: "work",
    label: "All options",
    description: "Every model, their order, agent defaults and all templates.",
    next: "build",
    nextTitle: "Show folder details?",
    nextExplanation:
      "This adds raw paths and folder details in Models, and the Autonomous choice in Build.",
  },
  build: {
    id: "build",
    label: "Everything",
    description: "All options, including raw paths and folder details.",
    next: "",
    nextTitle: "",
    nextExplanation: "",
  },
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
  const focus = queryParams.focus === "approvals" ? { focus: "approvals" } : {};
  if (!parts.length) return { name: "chat", params: focus };
  if (parts[0] === "connectors") return { name: "plugins", params: { section: "connectors" } };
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
  // A page that Eva no longer has: the chats open, with this sentence.
  if (parts[0] === "releases") {
    return { name: "chat", params: {}, gone: "Eva no longer has release plans, and the ones you made stay in her data folder." };
  }
  // Only an address made of two IDs can select a conversation. A query string
  // cannot substitute a different agent, thread or computer.
  if (parts[0] === "chat") {
    if (pathPart === "chat" || pathPart === "chat/") return { name: "chat", params: focus };
    const match = /^chat\/([\w.-]+)(?:\/([\w.-]+))?$/.exec(pathPart);
    if (!match || [match[1], match[2]].some(id => id === "." || id === "..")) {
      return { name: "chat", params: { invalidChat: true } };
    }
    return { name: "chat", params: { ...focus, agent: match[1], thread: match[2] } };
  }
  // A chat or a session on another computer, see other-session.js.
  if (parts[0] === "there" && parts[1]) {
    const [there, kind = "", id = "", agent = ""] = parts.slice(1).map(decodeURIComponent);
    return { name: "chat", params: { there, kind, id, agent } };
  }
  const known = new Set(["today", "first-steps", "chat", "agents", "connections", "usage", "market", "library", "templates", "sessions", "routines", "computer", "models", "packs", "machines", "plugins", "settings", "terminal"]);
  if (known.has(parts[0])) {
    return { name: parts[0], params: queryParams };
  }
  return { name: "chat", params: focus };
}

// The entry of the menu that a page belongs to. A page without one is reached by Search, by its old
// address, or from the page that names it.
const BELONGS = { "run-detail": "runs", usage: "settings", models: "settings", machines: "settings", computer: "settings", terminal: "settings",
  market: "connections", plugins: "connections", packs: "connections" };
export function navKeyForRoute(routeName) {
  return BELONGS[routeName] || routeName;
}

export function syncNavCurrent(routeName) {
  const key = navKeyForRoute(routeName);
  for (const node of document.querySelectorAll("[data-route]")) {
    if (node.dataset.route === key) node.setAttribute("aria-current", "page");
    else node.removeAttribute("aria-current");
  }
}

let saidTitle = "";

export function updatePageChrome(title, section = title) {
  const headerTitle = $("header-title");
  if (headerTitle) headerTitle.textContent = title;
  const headerSection = $("header-section");
  if (headerSection) headerSection.textContent = section || title;
  document.title = pageTitle(title);
  // A page is drawn again with each answer that arrives. Saying its name each time would cut off
  // whatever a screen reader has just begun to say.
  if (title === saidTitle) return;
  saidTitle = title;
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

export const agentHref = (id, section = "profile") =>
  "#/agents?id=" + encodeURIComponent(id) + "&section=" + section;

/** Whether the page shows a chat of another computer, and none of this one. */
export const isThere = () => location.hash.startsWith("#/there/");
