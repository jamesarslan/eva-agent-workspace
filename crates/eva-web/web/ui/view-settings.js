import { freeHandTools } from "./agent-setup.js";
import { watchSettings } from "./watch-sources.js";
import { reviewRemoteMemory, closeRemoteMemory } from "./memory-remote.js";
// Settings view: How much to show, Appearance, Connection, Phone, Safety level, who does the work,
// the models in order, Setup guide, and About.

import { clear, el, formatDateTime, prefersReducedMotion } from "./dom.js";
import { petSettings } from "./companions.js";
import { deviceChecks } from "./device-checks.js";
import {
  chip,
  commandBox,
  offlineChecks,
  customSelect,
  empty,
  errorWithCommand,
  icon,
  kv,
  mark,
  notice,
  panel,
  skeleton,
  workLevelRaiseCommand,
  workLevelTitle,
} from "./components.js";
import {
  bindMemoryScope,
  clearSecretsVault,
  deleteMemoryEntry,
  fetchMemoryConfig,
  fetchMemoryEntries,
  fetchMemoryScopes,
  memoryConsolidation,
  fetchProjects,
  fetchSecretsConfig,
  rateMemoryEntry,
  recordMemoryEntry,
  saveMemoryConfig,
  saveSecretsConfig,
  trialPage,
} from "./api.js";
import { openFolderPickerDialog } from "./folder-picker.js";
import { attachPastedSecretGuard, clearDraftSecrets, credentialSettingsLinks, detectSecrets, setCachedSecretsConfig } from "./secrets.js";
import { isLevelVisible, LEVELS, LEVEL_META, normalizeLevel } from "./router.js";
import { settingsGuideButton } from "./settings-guide.js";
import { clearMessaging, messagingPanel } from "./settings-messaging.js";
const APPEARANCE_OPTIONS = [
  { id: "system", label: "System" },
  { id: "light", label: "Light" },
  { id: "dark", label: "Dark" },
];
let temporaryPalette = false;

const ROUTE_CHOICES = [
  {
    id: "default",
    title: "Eva chooses",
    description: "Eva picks the agent for each task from the ones installed on your server.",
  },
  {
    id: "agy-only",
    title: "Antigravity only",
    description: "Every new run uses the Antigravity command line on your server with your Gemini subscription.",
  },
];

const SETTINGS_MAP_GROUPS = [
  {
    level: "chat",
    title: "Essentials",
    subtitle: "Everyday settings",
    items: [
      {
        id: "general",
        title: "General",
        desc: "Appearance and how much Eva shows.",
        keywords: "theme light dark system display color palette classic ocean paper sidebar essentials all tools everything",
        anchor: "settings-level-panel",
      },
      {
        id: "agents",
        title: "Agents",
        desc: "Choose an agent’s instructions, skills, screen and project.",
        keywords: "memory computer permissions workspace",
        href: "#/agents",
      },
      {
        id: "usage",
        title: "Usage",
        desc: "Explore message counts, tokens and skills by agent.",
        keywords: "activity statistics model chart",
        href: "#/usage",
      },
      {
        id: "apps",
        title: "Connections",
        desc: "Find apps, subscriptions and MCP servers.",
        keywords: "plugins accounts providers sign in",
        href: "#/connections",
      },
      {
        id: "models",
        title: "Models",
        desc: "Manage model accounts, agent sign-ins and downloads.",
        keywords: "provider api key subscription OpenRouter Vertex Gemini",
        href: "#/models",
      },
      {
        id: "chat-defaults",
        title: "Chat defaults",
        desc: "Set the Chat agent and mode, configure FreeHand or change Watch preferences.",
        keywords: "engine default chat mode agent availability plan freeform build live monitor",
        anchor: "settings-harness-panel",
        feature: "chat_defaults",
      },
      {
        id: "plugins",
        title: "Plugins & connectors",
        desc: "Connected accounts and allowed tools.",
        href: "#/plugins",
      },
      {
        id: "memory",
        title: "Folder memory",
        desc: "Save notes, decisions and project best practices on this device or a paired computer.",
        keywords: "recall automatic group",
        anchor: "settings-memory-panel",
      },
      {
        id: "safety",
        title: "Safety & sandbox",
        desc: "Review approvals and Safe, Balanced or Turbo mode.",
        anchor: "settings-work-level-panel",
        feature: "work_level",
      },
      {
        id: "privacy",
        title: "Pasted secrets",
        desc: "Protect passwords, tokens and API keys in messages.",
        anchor: "settings-secrets-panel",
      },
      {
        id: "connection",
        title: "Connection",
        desc: "Check sign-in status and sign out of this browser.",
        anchor: "settings-connection-panel",
      },
      {
        id: "messaging",
        title: "Messaging",
        desc: "Connect Telegram or WhatsApp Business and practice private chat commands.",
        keywords: "channels bot number",
        anchor: "settings-messaging-panel",
        feature: "chat_channels",
      },
      {
        id: "phone",
        title: "Phone",
        desc: "Connect the iPhone app with a code to scan.",
        anchor: "settings-phone-panel",
        feature: "phone_pairing",
      },
      {
        id: "templates",
        title: "Templates",
        desc: "Create and reuse prompts in Chat and Work.",
        keywords: "starter palette personal saved recipes prompt slash template mall mallar",
        href: "#/templates",
      },
      {
        id: "system",
        title: "System",
        desc: "First steps, offline checks and version details.",
        keywords: "setup guide about",
        anchor: "settings-setup-panel",
      },
      {
        id: "updates",
        title: "Maintenance",
        desc: "Check for updates and see installation details.",
        anchor: "settings-maintenance-panel",
      },
    ],
  },
  {
    level: "work",
    title: "More tools",
    subtitle: "Tools, routines, builds and agents",
    items: [
      {
        id: "packs",
        title: "Packs",
        desc: "Install and manage starter packs on this computer.",
        href: "#/packs",
      },
      {
        id: "routines",
        title: "Routines & notices",
        desc: "Scheduled tasks and automatic checks.",
        href: "#/routines",
      },
      {
        id: "factories",
        title: "Build",
        desc: "Code factories, their workers, and run history.",
        href: "#/factories",
      },
      {
        id: "machines",
        title: "Other computers",
        desc: "Extra machines paired with Eva.",
        href: "#/machines",
      },
      {
        id: "model-order",
        title: "Model order",
        desc: "Which model Eva tries first, and which next if it is busy.",
        anchor: "settings-models-order-panel",
      },
      {
        id: "run-route",
        title: "Default coding agent",
        desc: "Choose the agents that do the work for new runs.",
        anchor: "settings-run-route-panel",
      },
    ],
  },
];

function scrollToSettingsAnchor(anchorId, onCategorySelect) {
  const target = document.getElementById(anchorId);
  if (!target) return;
  if (onCategorySelect && target.dataset && target.dataset.settingsCategory) {
    onCategorySelect(target.dataset.settingsCategory);
  }
  if (target.hidden) return;
  target.tabIndex = -1;
  if (typeof target.focus === "function") target.focus({ preventScroll: true });
  if (typeof target.scrollIntoView === "function") {
    target.scrollIntoView({ behavior: prefersReducedMotion() ? "auto" : "smooth", block: "start" });
  }
}

function buildSettingsMap(level, features, previousFilter, onAnchor) {
  const nav = el("nav", {
    class: "settings-map",
    id: "settings-map",
    attrs: { "aria-label": "Settings map" },
  });
  const filter = el("input", {
    id: "settings-map-filter",
    type: "search",
    value: previousFilter?.value || "",
    placeholder: "Search settings",
    attrs: { "aria-label": "Filter settings shortcuts", "aria-controls": nav.id, autocomplete: "off" },
  });
  if (previousFilter && previousFilter === document.activeElement) {
    filter.setSelectionRange(previousFilter.selectionStart, previousFilter.selectionEnd, previousFilter.selectionDirection);
  }
  const status = el("p", { class: "settings-map-status sr-only", attrs: { role: "status" } });
  const browse = el("button", {
    type: "button", class: "btn sm", id: "settings-shortcuts", text: "Shortcuts",
    attrs: { "aria-controls": nav.id, "aria-expanded": "false" },
    on: { click: () => {
      if (!nav.hidden) filter.value = "";
      setExpanded(nav.hidden);
      filterLinks();
    } },
  });
  function setExpanded(show) {
    nav.hidden = !show;
    browse.setAttribute("aria-expanded", String(show));
  }
  setExpanded(Boolean(filter.value || previousFilter?.closest?.(".settings-view")?.querySelector("#settings-shortcuts")?.getAttribute("aria-expanded") === "true"));
  nav.append(status);

  for (const group of SETTINGS_MAP_GROUPS) {
    const grid = el("div", { class: "settings-map-grid" });
    for (const item of group.items) {
      // Older versions may lack the feature behind a shortcut.
      if (item.feature && !features.includes(item.feature)) continue;
      const isAnchor = Boolean(item.anchor);
      const card = el(
        "a",
        {
          class: "settings-map-card",
          id: "settings-map-link-" + item.id,
          title: item.desc,
          href: isAnchor ? "#/settings" : item.href,
          attrs: {
            "data-settings-map-item": item.id,
            "data-settings-map-level": group.level,
            "data-search-terms": item.keywords,
          },
          on: isAnchor
            ? {
                click: (ev) => {
                  ev.preventDefault();
                  filter.value = "";
                  setExpanded(false);
                  filterLinks();
                  onAnchor(item.anchor);
                },
              }
            : undefined,
        },
        el("span", { class: "settings-map-card-title", text: item.title }),
        el("span", { class: "settings-map-card-desc", text: item.desc }),
      );
      grid.append(card);
    }

    const sec = el(
      "section",
      {
        class: "settings-map-group",
        hidden: !isLevelVisible(group.level, level),
        attrs: {
          "data-level": group.level,
          "data-settings-map-group": group.level,
        },
      },
      el(
        "div",
        { class: "settings-map-group-head" },
        el("h2", { class: "settings-map-group-title", text: group.title }),
        el("p", { class: "settings-map-group-sub", text: group.subtitle }),
      ),
      grid,
    );
    nav.append(sec);
  }

  function filterLinks() {
    const query = filter.value.trim().toLowerCase();
    const terms = query.split(/\s+/);
    let count = 0, hiddenMatches = false;
    for (const group of nav.querySelectorAll("[data-settings-map-group]")) {
      let matches = 0;
      for (const link of group.querySelectorAll("[data-settings-map-item]")) {
        const text = [link.firstElementChild.textContent, link.title, link.dataset.searchTerms].join(" ").toLowerCase();
        link.hidden = !terms.every((term) => text.includes(term));
        if (!link.hidden) matches++;
      }
      // The app controls the group's hidden attribute when the display level changes.
      group.classList.toggle("is-empty", !matches);
      if (!group.hidden) count += matches;
      else if (matches) hiddenMatches = true;
    }
    nav.classList.toggle("is-filtered", Boolean(query));
    status.classList.toggle("sr-only", count > 0);
    if (!query) status.textContent = "";
    else if (count) status.textContent = count + (count === 1 ? " shortcut found." : " shortcuts found.");
    else status.textContent = hiddenMatches
      ? "Choose All tools in General to see these shortcuts."
      : "No matching shortcuts. Try another word or clear the search.";
  }
  filter.addEventListener("input", () => { setExpanded(Boolean(filter.value.trim())); filterLinks(); });
  filter.addEventListener("keydown", (ev) => {
    if (ev.isComposing) return;
    if (ev.key === "Escape" && (!nav.hidden || filter.value)) {
      ev.preventDefault();
      ev.stopPropagation();
      filter.value = "";
      setExpanded(false);
      filterLinks();
    } else if (ev.key === "ArrowDown" || ev.key === "Enter") {
      if (nav.hidden) { setExpanded(true); ev.preventDefault(); return; }
      const link = nav.querySelector("[data-settings-map-group]:not([hidden]) a:not([hidden])");
      if (!link) return;
      ev.preventDefault();
      if (ev.key === "Enter") link.click();
      else link.focus();
    }
  });
  // The initial list is unfiltered. Only walk it when restoring a saved search.
  if (filter.value) filterLinks();
  function close() {
    filter.value = "";
    setExpanded(false);
    filterLinks();
  }
  return { nav, filter, browse, close };
}

function buildLevelPanel(level, onLevelChange) {
  const current = normalizeLevel(level);
  const p = panel("How much to show");
  p.el.dataset.level = "chat";
  p.el.id = "settings-level-panel";

  const group = el("div", {
    class: "segmented",
    attrs: { role: "group", "aria-label": "How much to show", "aria-describedby": "settings-level-hint" },
  });
  for (const id of LEVELS) {
    const meta = LEVEL_META[id];
    group.append(el("button", {
      id: "settings-level-choice-" + id, class: "seg-btn", type: "button", text: meta.label,
      title: meta.description, attrs: { "aria-pressed": String(current === id), "data-level-choice": id },
      on: { click: () => onLevelChange?.(id) },
    }));
  }
  p.body.append(group, el("p", {
    id: "settings-level-hint", class: "hint",
    text: "Choose All tools for runs and model order, or Everything for full paths too. Saved in this browser.",
  }));
  return p.el;
}

function buildAppearancePanel(themeChoice, onThemeChange) {
  const p = panel("Appearance", { id: "settings-appearance-panel" });
  p.el.dataset.level = "chat";
  const seg = el("div", {
    class: "segmented",
    attrs: { role: "group", "aria-label": "Appearance" },
  });
  for (const opt of APPEARANCE_OPTIONS) {
    seg.append(el("button", {
      id: "settings-appearance-choice-" + opt.id, class: "seg-btn", type: "button", text: opt.label,
      attrs: { "aria-pressed": String(themeChoice === opt.id) },
      on: { click: () => onThemeChange(opt.id) },
    }));
  }
  const palettes = el("div", {
    class: "settings-palettes", attrs: { role: "group", "aria-label": "Color palette" },
  });
  const currentPalette = document.documentElement?.dataset?.palette || "classic";
  const hint = el("p", { class: "hint", attrs: { role: "status" } });
  const explain = () => {
    hint.textContent = temporaryPalette
      ? "Your browser couldn’t save this palette. It applies until you reload."
      : "System follows your device. Each palette has a light and a dark version.";
  };
  for (const name of ["Classic", "Ocean", "Paper"]) {
    const id = name.toLowerCase();
    const button = el("button", {
      id: "settings-palette-" + id, class: "btn quiet", type: "button",
      attrs: { "aria-pressed": String(currentPalette === id) },
      on: { click: () => {
        document.documentElement.dataset.palette = id;
        try {
          localStorage.setItem("eva.palette", id);
          temporaryPalette = localStorage.getItem("eva.palette") !== id;
        } catch { temporaryPalette = true; }
        for (const other of palettes.children) other.setAttribute("aria-pressed", String(other === button));
        explain();
      } },
    }, el("span", { class: "settings-swatch", attrs: { "aria-hidden": "true" } }), name);
    palettes.append(button);
  }
  explain();
  p.body.append(seg, palettes, hint, el("button", {
    class:"btn", type:"button", text:"Companion & color", on:{click:petSettings},
  }));
  return p.el;
}

function buildTemplatesPanel(editable) {
  const p = panel("Templates", { id: "settings-templates-panel" });
  p.el.dataset.level = "chat";
  p.body.append(el("div", { class: "settings-setup-row" },
    el("p", { class: "hint", text: editable
      ? "Save prompts and reuse them with /template in Chat or Work."
      : "Type /template in Chat or Work to choose a prompt." }),
    el("a", { class: "btn link", id: "settings-templates-link", href: "#/templates" },
      editable ? "Manage templates" : "Open templates", icon("forward")),
  ));
  return p.el;
}

function buildConnectionPanel({ authEnforced, signedIn, onSignOut }) {
  const p = panel("Connection", { id: "settings-connection-panel" });
  p.el.dataset.level = "chat";
  const serverAddress =
    typeof window !== "undefined" && window.location && window.location.origin
      ? window.location.origin
      : "This server";

  let statusText = "No sign-in required on this server";
  if (authEnforced) {
    statusText = signedIn ? "Signed in" : "Not signed in";
  }

  p.body.append(
    kv([
      ["Server address", serverAddress],
      ["Sign-in", statusText],
    ]),
  );

  if (authEnforced && signedIn) {
    p.body.append(
      el(
        "div",
        { class: "settings-actions" },
        el("button", {
          class: "btn sm",
          type: "button",
          text: "Sign out",
          on: { click: onSignOut },
        }),
      ),
    );
  }

  return p.el;
}

const PHONE_ADDRESS_LABELS = {
  same_network: "Same network",
  vpn: "VPN",
  internet: "Internet",
};

export function phoneAddressLabel(kind) {
  return PHONE_ADDRESS_LABELS[String(kind || "").trim().toLowerCase()] || "Address";
}

// "Works for 9:41 more" until the deadline (milliseconds), then "" once the code has run out.
export function phoneCountdownText(deadlineMs, nowMs = Date.now()) {
  const deadline = Number(deadlineMs);
  if (!Number.isFinite(deadline)) return "";
  const left = Math.ceil((deadline - nowMs) / 1000);
  if (left <= 0) return "";
  const mins = Math.floor(left / 60);
  const secs = left % 60;
  return "Works for " + mins + ":" + String(secs).padStart(2, "0") + " more";
}

// The code to scan, drawn by the daemon as SVG. It is shown through <img> (a data: address the
// page's CSP allows), so nothing inside it can run, and only text that is an SVG document is used.
export function phoneQrImageSrc(svg) {
  if (typeof svg !== "string") return "";
  const text = svg.trim();
  if (!/^(<\?xml[^>]*>\s*)?<svg[\s>]/i.test(text)) return "";
  return "data:image/svg+xml;charset=utf-8," + encodeURIComponent(text);
}

function phoneAddresses(data) {
  if (Array.isArray(data.addresses) && data.addresses.length) {
    return data.addresses.filter((a) => a && typeof a.url === "string" && a.url.trim());
  }
  return (Array.isArray(data.urls) ? data.urls : [])
    .filter((u) => typeof u === "string" && u.trim())
    .map((url) => ({ url, kind: "" }));
}

function phoneNotes(data) {
  const notes = Array.isArray(data && data.notes)
    ? data.notes.filter((t) => typeof t === "string" && t.trim())
    : [];
  if (!notes.length) return null;
  return el(
    "ul",
    { class: "phone-notes", id: "settings-phone-notes" },
    notes.map((t) => el("li", { text: t })),
  );
}

function buildPhonePanel({
  starting,
  cancelling,
  error,
  data,
  status,
  deadline,
  connected,
  expired,
  onStart,
  onCancel,
}) {
  const p = panel("Phone", { id: "settings-phone-panel" });
  p.el.dataset.level = "chat";
  p.body.append(
    el("p", {
      class: "phone-intro",
      text:
        "Connect the Eva app on your iPhone to this computer: show a code here and scan it with the app. The code works once and for 10 minutes, and gives the phone the same sign-in token this computer uses.",
    }),
  );

  if (connected) {
    p.body.append(notice("ok", connected + " is connected."));
  } else if (expired) {
    p.body.append(notice("warn", "The code expired. Show a new code to try again."));
  }
  if (error) {
    p.body.append(notice("danger", error, { title: "Could not show a code" }));
  }

  const active = Boolean(data && data.code);
  if (active) {
    const src = phoneQrImageSrc(data.qr_svg);
    const addresses = phoneAddresses(data);
    p.body.append(
      el(
        "div",
        { class: "phone-pair", id: "settings-phone-code" },
        src
          ? el(
              "div",
              { class: "phone-qr", id: "settings-phone-qr" },
              el("img", {
                class: "phone-qr-img",
                src,
                alt: "Code to scan with the Eva app on your iPhone",
                attrs: { width: "240", height: "240" },
              }),
            )
          : null,
        el(
          "div",
          { class: "phone-pair-details" },
          addresses.length
            ? el(
                "div",
                { class: "phone-addresses-block" },
                el("p", { class: "phone-label", text: "The phone will try these addresses:" }),
                el(
                  "ul",
                  { class: "phone-addresses", id: "settings-phone-addresses" },
                  addresses.map((a) =>
                    el(
                      "li",
                      { attrs: { "data-phone-address-kind": a.kind || "" } },
                      el("span", { class: "phone-address-kind", text: phoneAddressLabel(a.kind) }),
                      el("code", { class: "phone-address-url", text: a.url }),
                    ),
                  ),
                ),
              )
            : null,
          typeof data.link === "string" && data.link
            ? el(
                "div",
                { class: "phone-link-block" },
                el("p", { class: "phone-label", text: "Or open this link on the phone:" }),
                el("code", { class: "phone-link", id: "settings-phone-link", text: data.link }),
              )
            : null,
          el("p", {
            class: "phone-countdown",
            id: "settings-phone-countdown",
            attrs: { "aria-live": "off" },
            text: phoneCountdownText(deadline) || "Works for 10:00 more",
          }),
          phoneNotes(data),
          el(
            "div",
            { class: "actions" },
            el("button", {
              class: "btn sm",
              type: "button",
              id: "settings-phone-cancel",
              text: cancelling ? "Cancelling…" : "Cancel",
              disabled: Boolean(cancelling),
              on: { click: () => onCancel && onCancel() },
            }),
          ),
        ),
      ),
    );
  } else {
    if (data && !data.code) {
      // No address a phone can reach: the notes say how to make this computer reachable.
      p.body.append(
        el(
          "div",
          { class: "phone-unreachable", id: "settings-phone-unreachable" },
          el("p", {
            class: "phone-label",
            text: "A phone cannot reach this computer yet, so there is no code to show.",
          }),
          phoneNotes(data),
        ),
      );
    }
    p.body.append(
      el(
        "div",
        { class: "settings-actions" },
        el("button", {
          class: "btn sm primary",
          type: "button",
          id: "settings-phone-start",
          text: starting ? "Making a code…" : "Show a code",
          disabled: Boolean(starting),
          on: { click: () => onStart && onStart() },
        }),
      ),
    );
  }

  const last = status && status.last_claim;
  if (last && last.device_name) {
    const when = formatDateTime(last.at);
    // `eva connect` makes the same kind of code for a browser on another computer.
    const lead = last.kind === "browser" ? "Last browser connected: " : "Last phone connected: ";
    p.body.append(
      el("p", {
        class: "hint",
        id: "settings-phone-last",
        text: lead + last.device_name + (when ? " · " + when : "") + ".",
      }),
    );
  }
  return p.el;
}

const WORK_LEVEL_SET_FROM = {
  setup: "during setup",
  computer: "on the computer",
  app: "from an app",
};

export function workLevelSetFromText(raw) {
  return WORK_LEVEL_SET_FROM[String(raw || "").trim().toLowerCase()] || "";
}

function workLevelList(title, items, kind) {
  const list = Array.isArray(items) ? items.filter((t) => typeof t === "string" && t.trim()) : [];
  if (!list.length) return null;
  return el(
    "div",
    { class: "work-level-list", attrs: { "data-work-level-list": kind } },
    el("p", { class: "work-level-list-title", text: title }),
    el(
      "ul",
      null,
      list.map((t) => el("li", { text: t })),
    ),
  );
}

function factoryLevelNames(ids) {
  const names = { guarded: "Guarded", assisted: "Assisted", autonomous: "Autonomous" };
  return (Array.isArray(ids) ? ids : []).map((id) => names[id] || id).join(", ");
}

function buildWorkLevelCard(lvl, rank, currentRank, props) {
  const { data, saving, confirmId, onAskLower, onCancelLower, onConfirmLower } = props;
  const isCurrent = rank === currentRank;
  const isLower = currentRank >= 0 && rank < currentRank;
  const isHigher = currentRank >= 0 && rank > currentRank;
  const title = lvl.title || workLevelTitle(data, lvl.id);

  const card = el(
    "article",
    {
      class: "work-level-card" + (isCurrent ? " is-current" : ""),
      attrs: {
        "data-work-level-card": lvl.id,
        "aria-current": isCurrent ? "true" : null,
      },
    },
    el(
      "div",
      { class: "work-level-card-head" },
      el("h3", { class: "work-level-card-title", text: title }),
      isCurrent ? chip("Current", "accent") : null,
    ),
    lvl.tagline ? el("p", { class: "work-level-tagline", text: lvl.tagline }) : null,
    lvl.summary ? el("p", { class: "work-level-summary", text: lvl.summary }) : null,
    workLevelList("Without asking", lvl.without_asking, "without-asking"),
    workLevelList("Asks first", lvl.asks_first, "asks-first"),
    Array.isArray(lvl.factory_levels) && lvl.factory_levels.length
      ? el("p", {
          class: "work-level-factories",
          text: "Factory modes include " + factoryLevelNames(lvl.factory_levels) + ".",
        })
      : null,
    workLevelList("Good to know", lvl.limits, "limits"),
  );

  if (isLower) {
    if (confirmId === lvl.id) {
      card.append(
        el(
          "div",
          {
            class: "work-level-confirm",
            attrs: { role: "group", "aria-label": "Confirm switching to " + title },
          },
          el("p", {
            class: "work-level-confirm-text",
            text:
              (trialPage ? "Switch this trial to " : "Switch this computer to ") +
              title +
              "? " +
              (lvl.tagline || "") +
              (trialPage ? " You can’t raise it again in the browser." :
                " Raising it again only works at the computer Eva runs on."),
          }),
          el(
            "div",
            { class: "actions" },
            el("button", {
              class: "btn sm primary",
              type: "button",
              text: saving ? "Switching…" : "Yes, switch to " + title,
              disabled: Boolean(saving),
              attrs: { "data-work-level-confirm": lvl.id },
              on: { click: () => onConfirmLower && onConfirmLower(lvl.id) },
            }),
            el("button", {
              class: "btn sm quiet",
              type: "button",
              text: "Cancel",
              disabled: Boolean(saving),
              on: { click: () => onCancelLower && onCancelLower() },
            }),
          ),
        ),
      );
    } else {
      card.append(
        el(
          "div",
          { class: "actions" },
          el("button", {
            class: "btn sm",
            type: "button",
            text: "Switch to " + title,
            disabled: Boolean(saving),
            attrs: { "data-work-level-lower": lvl.id },
            on: { click: () => onAskLower && onAskLower(lvl.id) },
          }),
        ),
      );
    }
  } else if (isHigher && !trialPage) {
    card.append(
      el(
        "div",
        { class: "work-level-raise", attrs: { "data-work-level-raise": lvl.id } },
        el("p", { class: "work-level-raise-text",
          text: lvl.id === "turbo" ? "Run this on the computer running Eva, then type turbo to confirm." :
            "Run this once on the computer running Eva." }),
        commandBox(workLevelRaiseCommand(data, lvl.id)),
      ),
    );
  }

  return card;
}

function buildWorkLevelHistory(data) {
  const history = data && data.history;
  const list = Array.isArray(history) ? history.filter((h) => h && h.to) : [];
  if (!list.length) return null;
  const rows = el("ul", { class: "work-level-history-list" });
  for (const item of list) {
    const parts = [];
    const when = formatDateTime(item.at);
    if (when) parts.push(when);
    const fromTitle = item.from ? workLevelTitle(data, item.from) : "";
    parts.push((fromTitle ? fromTitle + " → " : "") + workLevelTitle(data, item.to));
    const where = workLevelSetFromText(item.set_from);
    if (where) parts.push(where);
    rows.append(el("li", { class: "work-level-history-row", text: parts.join(" · ") }));
  }
  return el(
    "div",
    { class: "work-level-history", id: "settings-work-level-history" },
    el("h3", { class: "work-level-history-title", text: "Recent changes" }),
    rows,
  );
}

function buildWorkLevelPanel(props) {
  const { loading, error, data, notice: savedNotice, actionError, actionCommand, onRetry } = props;
  const p = panel("Safety & Sandbox", { id: "settings-work-level-panel" });
  p.body.append(
    notice(
      "info",
      "In Work, choose OMP → Use once when offered. Balanced is enough. Pushes, installs and secrets still need approval.",
      { title: "Hands-free edits and tests" },
    ),
    el("p", { class: "work-level-intro", text:
      "Turbo gives workers wider access across this computer. Even on Balanced, commands can reach files outside the project. Turn on the project’s Sandbox for operating system limits." }),
    el("p", {
      class: "work-level-intro",
      text: trialPage
        ? "This trial has its own safety level. You can lower it here. If your launcher offers Trial safety, you can raise it there."
        : "This safety level applies to the whole computer. You can lower it here. To raise it, use the computer running Eva.",
    }),
  );

  const levels = data && Array.isArray(data.levels) ? data.levels.filter((l) => l && l.id) : [];
  if (loading && !levels.length) {
    p.body.append(skeleton(3, "safety level"));
    return p.el;
  }
  if (error && !levels.length) {
    p.body.append(
      notice("danger", error, {
        title: "Could not load the safety level",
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
    return p.el;
  }
  if (!levels.length) return p.el;

  const currentRank = levels.findIndex((l) => l.id === data.level);
  const current = currentRank >= 0 ? levels[currentRank] : null;
  if (current) {
    const where = workLevelSetFromText(data.set_from);
    const when = formatDateTime(data.set_at);
    const setLine = [where ? "Set " + where : "", when].filter(Boolean).join(", ");
    p.body.append(
      el(
        "p",
        { class: "work-level-current", id: "settings-work-level-current" },
        trialPage ? "This trial is at " : "This computer is at ",
        el("strong", { text: current.title || workLevelTitle(data, current.id) }),
        ". " + (current.tagline || ""),
        setLine ? el("span", { class: "work-level-set", text: " " + setLine + "." }) : null,
      ),
    );
  }

  if (savedNotice) {
    p.body.append(notice("ok", savedNotice));
  }
  if (actionError) {
    p.body.append(errorWithCommand(actionError, actionCommand));
  }

  const grid = el("div", { class: "work-level-cards", attrs: { role: "list" } });
  levels.forEach((lvl, rank) => {
    const card = buildWorkLevelCard(lvl, rank, currentRank, { ...props, data });
    card.setAttribute("role", "listitem");
    grid.append(card);
  });
  p.body.append(grid);

  const history = buildWorkLevelHistory(data);
  if (history) p.body.append(history);
  return p.el;
}

// The agents installed on the server, and Eva's first pick among them when she chooses.
function buildAgentsBlock({ route, saving, pickSaving, onChangeFirstPick }) {
  const profiles = Array.isArray(route && route.profiles)
    ? route.profiles.filter((p) => p && typeof p.id === "string" && p.id)
    : [];
  if (!profiles.length) return null;
  const agyOnly = route.policy === "agy-only";
  const canPick = route.can_set_default_profile === true && typeof onChangeFirstPick === "function";
  const firstPick = typeof route.default_profile === "string" ? route.default_profile : "";
  const busy = Boolean(saving || pickSaving);
  const installedCount = profiles.filter((p) => p.installed === true).length;
  const labelOf = (id) => {
    const found = profiles.find((p) => p.id === id);
    return (found && found.label) || "";
  };

  const block = el(
    "div",
    { class: "agents-block", id: "settings-agents" },
    el(
      "div",
      { class: "agents-head" },
      el("h3", { class: "agents-title", text: "Run agents on this server" }),
      el("span", {
        class: "agents-count",
        text: installedCount + " of " + profiles.length + " installed",
      }),
    ),
  );

  if (canPick) {
    block.append(
      el("p", {
        class: "agents-intro",
        id: "settings-first-pick-intro",
        text: agyOnly
          ? "Your first choice is not used while Antigravity only is on. Eva keeps it for later."
          : "Choose the agent Eva tries first for new runs.",
      }),
    );
  } else if (firstPick && !agyOnly) {
    block.append(
      el("p", {
        class: "agents-intro",
        text: "Eva’s first pick is " + (labelOf(firstPick) || "set in the settings file") + ".",
      }),
    );
  }

  const list = el("div", {
    class: "rows agents-list",
    attrs: canPick
      ? { role: "radiogroup", "aria-label": "Eva’s first pick", "aria-busy": busy ? "true" : null }
      : null,
  });
  for (const prof of profiles) {
    const installed = prof.installed === true;
    const isPick = prof.id === firstPick;
    const label = prof.label || "Agent";
    const metaParts = [];
    if (prof.id === "agy-cli" && route.agy && typeof route.agy.version === "string" && route.agy.version.trim()) {
      metaParts.push("Version " + route.agy.version.trim());
    }
    if (agyOnly) metaParts.push(prof.allowed === true ? "Used for every run" : "Not used now");
    const chips = [];
    if (isPick) chips.push(chip(agyOnly ? "First pick, not used now" : "First pick", agyOnly ? "" : "accent"));
    if (pickSaving && pickSaving === prof.id) chips.push(chip("Saving…"));
    if (!installed) chips.push(chip("Not installed"));
    const main = el(
      "div",
      { class: "row-main" },
      el("span", { class: "row-title", text: label }),
      metaParts.length ? el("span", { class: "row-meta", text: metaParts.join(" · ") }) : null,
    );
    if (canPick) {
      const selectable = installed && !isPick;
      list.append(
        el(
          "button",
          {
            class: "row pick-row" + (isPick ? " is-selected" : "") + (installed ? "" : " is-unavailable"),
            type: "button",
            attrs: {
              role: "radio",
              "aria-checked": String(isPick),
              "aria-disabled": installed && !busy ? null : "true",
              "aria-label": label + (installed ? "" : ", not installed"),
              "data-pick-id": prof.id,
            },
            on: {
              click: () => {
                if (selectable && !busy) onChangeFirstPick(prof.id);
              },
            },
          },
          el("span", { class: "choice-radio", attrs: { "aria-hidden": "true" } }),
          main,
          el("span", { class: "row-end" }, chips),
        ),
      );
    } else {
      list.append(
        el(
          "div",
          { class: "row", attrs: { "data-agent-id": prof.id } },
          mark(installed ? "ok" : "idle"),
          main,
          el("span", { class: "row-end" }, chips),
        ),
      );
    }
  }
  block.append(list);

  if (canPick && route.default_profile_source === "owner") {
    block.append(
      el(
        "div",
        { class: "settings-actions" },
        el("button", {
          class: "btn sm",
          type: "button",
          id: "settings-first-pick-file",
          text: pickSaving === "file" ? "Saving…" : "Use the settings file’s first pick",
          attrs: { "aria-disabled": busy ? "true" : null },
          on: {
            click: () => {
              if (!busy) onChangeFirstPick(null);
            },
          },
        }),
      ),
    );
  }
  return block;
}

function buildRoutePanel({
  loading,
  saving,
  pickSaving,
  error,
  savedMessage,
  route,
  onChangePolicy,
  onChangeFirstPick,
  onRetry,
}) {
  const p = panel("Default run agent", { id: "settings-run-route-panel" });
  p.el.dataset.level = "work";
  if (loading && !route) {
    p.body.append(skeleton(3, "run route"));
    return p.el;
  }

  if (error && !route) {
    p.body.append(
      notice("danger", error, {
        title: "Could not load run route",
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
    return p.el;
  }

  if (error) {
    p.body.append(
      el(
        "div",
        { class: "field", id: "settings-route-error" },
        notice("danger", error, { title: "Not changed" }),
      ),
    );
  }

  const currentPolicy = (route && route.policy) || "default";
  const agyInstalled = route && route.agy ? route.agy.installed !== false : true;

  const group = el("div", {
    class: "choice-list",
    attrs: { role: "radiogroup", "aria-label": "Default agent for new runs" },
  });

  for (const choice of ROUTE_CHOICES) {
    const selected = currentPolicy === choice.id;
    const disabled = saving || Boolean(pickSaving) || (choice.id === "agy-only" && !agyInstalled);

    const card = el(
      "button",
      {
        class: "choice-card" + (selected ? " is-selected" : ""),
        type: "button",
        disabled,
        attrs: {
          role: "radio",
          "aria-checked": String(selected),
          "data-route-choice": choice.id,
        },
        on: {
          click: () => {
            if (!selected && !disabled) {
              onChangePolicy(choice.id);
            }
          },
        },
      },
      el(
        "div",
        { class: "choice-card-head" },
        el("span", { class: "choice-radio", attrs: { "aria-hidden": "true" } }),
        el("span", { class: "choice-title", text: choice.title }),
        selected ? chip("Active", "accent") : null,
      ),
      el("p", { class: "choice-desc", text: choice.description }),
    );
    group.append(card);
  }

  p.body.append(group);

  let status = "";
  if (!agyInstalled) {
    status = "Antigravity is not installed on this server, so runs cannot be limited to it.";
  } else if (saving || pickSaving) {
    status = "Saving your choice…";
  } else if (savedMessage) {
    status = savedMessage;
  } else if (route && route.changed_at) {
    status = "Last changed " + formatDateTime(route.changed_at) + ".";
  }
  if (status) {
    p.body.append(el("p", { class: "hint", id: "settings-route-status", text: status }));
  }

  const agents = route
    ? buildAgentsBlock({ route, saving, pickSaving, onChangeFirstPick })
    : null;
  if (agents) p.body.append(agents);

  return p.el;
}

export function plainLaneKind(kind) {
  const trimmed = String(kind || "").trim();
  if (!trimmed) return "Model";
  if (trimmed === "local") return "Local model on this computer";
  if (trimmed === "cloud") return "Cloud model";
  return trimmed;
}

export function laneKindExplanation(kind) {
  const lower = String(kind || "").trim().toLowerCase();
  if (lower.includes("vertex") || lower === "cloud") {
    return "A model service signed in with its own tool.";
  }
  if (
    lower.includes("openai") ||
    lower.includes("server") ||
    lower === "local" ||
    lower === "remote"
  ) {
    return "A model server on this or another computer.";
  }
  if (lower.includes("command") || lower.includes("cli")) {
    return "A command-line tool Eva runs.";
  }
  return "A model service Eva can send requests to.";
}

export function laneStateInfo(lane) {
  const enabled = lane && lane.enabled !== false;
  if (!enabled) {
    return {
      disabled: true,
      markState: "idle",
      chipText: "Switched off",
      chipKind: "",
      detail: "",
    };
  }
  if (lane && lane.needs_reauth === true) {
    return {
      disabled: false,
      markState: "warn",
      chipText: "Sign-in expired",
      chipKind: "warn",
      detail: typeof lane.detail === "string" ? lane.detail.trim() : "",
    };
  }
  if (lane && lane.reachable === true) {
    return {
      disabled: false,
      markState: "ok",
      chipText: "Reachable",
      chipKind: "ok",
      detail: "",
    };
  }
  if (lane && lane.reachable === false) {
    return {
      disabled: false,
      markState: "down",
      chipText: "Not reachable",
      chipKind: "danger",
      detail: "",
    };
  }
  return {
    disabled: false,
    markState: "idle",
    chipText: "Not checked yet",
    chipKind: "",
    detail: "",
  };
}

function buildLanesPanel({
  loading,
  error,
  data,
  unavailable,
  expandedLaneIds,
  onToggleLane,
  onRetry,
  modelOrder,
}) {
  if (modelOrder && modelOrder.available) {
    return buildModelOrderPanel({
      ...modelOrder,
      lanesData: unavailable ? null : data,
      expandedLaneIds,
      onToggleLane,
    });
  }
  if (unavailable) return null;

  const lanes = Array.isArray(data && data.lanes)
    ? data.lanes
    : Array.isArray(data)
      ? data
      : [];
  const p = panel("Model routing order", {
    count: data ? lanes.length : undefined,
    id: "settings-models-order-panel",
  });
  p.el.dataset.level = "work";

  if (loading && !data) {
    p.body.append(skeleton(3, "models"));
    return p.el;
  }

  if (error && !data) {
    p.body.append(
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
    return p.el;
  }

  p.body.append(
    el("p", {
      class: "lanes-intro",
      text: "Eva tries these models in order and moves down the list when one does not answer.",
    }),
  );

  if (!lanes.length) {
    p.body.append(empty("No models configured"));
    return p.el;
  }

  const list = el("div", { class: "rows" });
  lanes.forEach((lane, idx) => {
    const laneKey = String(lane.id || lane.label || idx);
    const info = laneStateInfo(lane);
    const metaParts = [plainLaneKind(lane.kind)];
    if (lane.host) metaParts.push(lane.host);
    if (!info.disabled && lane.checked_at) {
      metaParts.push("Checked " + formatDateTime(lane.checked_at));
    }

    const endChips = [];
    if (!info.disabled && lane.read_only) {
      endChips.push(chip("Backup, read-only", "warn"));
    }
    endChips.push(chip(info.chipText, info.chipKind));

    const isOpen = Boolean(expandedLaneIds && expandedLaneIds.has(laneKey));
    const details = el(
      "details",
      {
        class: "disclosure-row lane-row" + (info.disabled ? " is-disabled" : ""),
        open: isOpen,
        on: {
          toggle: (ev) => {
            if (onToggleLane) onToggleLane(laneKey, ev.currentTarget.open);
          },
        },
      },
      el(
        "summary",
        { class: "disclosure-summary lane-summary" },
        el(
          "div",
          { class: "lane-order" },
          el("span", { class: "lane-index", text: String(idx + 1) }),
          mark(info.markState),
        ),
        el(
          "div",
          { class: "row-main" },
          el("span", { class: "row-title", text: lane.label || lane.id || "Model" }),
          el("span", { class: "row-meta", text: metaParts.join(" · ") }),
          info.detail ? el("span", { class: "lane-detail", text: info.detail }) : null,
        ),
        el("div", { class: "row-end lane-chips" }, endChips),
      ),
      el(
        "div",
        { class: "disclosure-body lane-body" },
        el("p", { class: "disclosure-desc", text: laneKindExplanation(lane.kind) }),
      ),
    );
    list.append(details);
  });

  p.body.append(
    list,
    el(
      "p",
      { class: "hint", id: "settings-models-order-fixed" },
      "This Eva cannot change the order while it runs. To change it, run ",
      el("code", { text: "eva lanes move" }),
      " at the computer and restart Eva.",
    ),
  );
  return p.el;
}

const PURPOSE_WORDS = {
  reasoning: "Thinking and answers",
  fast_tool: "Quick tool steps",
  compaction: "Summing up long chats",
};

function purposeText(purposes) {
  const list = Array.isArray(purposes) && purposes.length ? purposes : Object.keys(PURPOSE_WORDS);
  return list.map((p) => PURPOSE_WORDS[p] || String(p)).join(", ");
}

const CHANGED_BY_WORDS = {
  app: "from an app",
  computer: "on the computer",
};

// The reachability check of /api/local/lanes for one model, matched by id.
function reachabilityOf(lanesData, id) {
  const list = Array.isArray(lanesData && lanesData.lanes)
    ? lanesData.lanes
    : Array.isArray(lanesData)
      ? lanesData
      : [];
  return list.find((l) => l && l.id === id) || null;
}

// Plain state of one model in the order: left out, off in the file, not ready, or how it answers.
export function orderRowState(row, reach) {
  if (row.off_by === "owner") {
    return { markState: "idle", chips: [chip("Left out")], detail: "", off: true };
  }
  if (row.off_by === "config" || row.on === false) {
    return {
      markState: "idle",
      chips: [chip("Off in the file")],
      detail: "Switched off in Eva’s settings file.",
      quiet: true,
      off: true,
    };
  }
  if (row.ready === false) {
    const why = typeof row.not_ready_reason === "string" ? row.not_ready_reason.trim() : "";
    return {
      markState: "warn",
      chips: [chip("Not ready", "warn")],
      detail: why ? "Not ready: " + why : "Not ready.",
      off: false,
    };
  }
  if (!reach) return { markState: "idle", chips: [], detail: "", off: false };
  const info = laneStateInfo({ ...reach, enabled: true });
  return {
    markState: info.markState,
    chips: [chip(info.chipText, info.chipKind)],
    detail: info.detail,
    off: false,
  };
}

function orderButton({ text, action, lane, label, disabled, pending, onClick }) {
  const names = {
    first: "Use " + label + " first",
    up: "Move " + label + " up",
    down: "Move " + label + " down",
    off: "Leave " + label + " out",
    on: "Bring " + label + " back",
  };
  return el("button", {
    class: "btn sm" + (action === "first" ? " order-first-btn" : ""),
    type: "button",
    text,
    attrs: {
      "aria-label": names[action],
      "aria-disabled": disabled || pending ? "true" : null,
      "data-order-lane": lane,
      "data-order-action": action,
    },
    on: {
      click: () => {
        if (!disabled && !pending) onClick();
      },
    },
  });
}

function buildModelOrderPanel({
  loading,
  error,
  data,
  saving,
  actionError,
  lanesData,
  expandedLaneIds,
  onToggleLane,
  onFirst,
  onMove,
  onLeaveOut,
  onBringBack,
  onReset,
  onRetry,
}) {
  const rows = Array.isArray(data && data.lanes) ? data.lanes.filter((l) => l && l.id) : [];
  const p = panel("Model routing order", {
    count: data ? rows.length : undefined,
    id: "settings-models-order-panel",
  });
  p.el.dataset.level = "work";
  p.el.dataset.orderChangeable = "true";
  p.body.append(el("p", { class: "hint" },
    "This order applies to Eva’s own replies. To choose a ChatGPT model or default sign-in, open ",
    el("a", { attrs: { href: "#/models" }, text: "Models → Agent sign-ins" }), "."));

  if (loading && !data) {
    p.body.append(skeleton(3, "models"));
    return p.el;
  }
  if (error && !data) {
    p.body.append(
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
    return p.el;
  }

  p.body.append(
    el("p", {
      class: "lanes-intro",
      text: "Eva tries these models in order and moves down the list when one does not answer. Changes apply from the next message, without a restart.",
    }),
  );

  if (!rows.length) {
    p.body.append(empty("No models configured"));
    return p.el;
  }

  const labelOf = (row) => row.label || "This model";
  const first = rows.find((r) => r.id === data.answers_first) || null;
  // The daemon names the first model that is on and ready; the last check may say it cannot answer.
  const firstReach = first ? reachabilityOf(lanesData, first.id) : null;
  let firstStuck = "";
  if (firstReach && firstReach.enabled !== false && firstReach.needs_reauth === true) {
    firstStuck = " Its sign-in has expired, so Eva uses the next model until it is signed in again.";
  } else if (firstReach && firstReach.enabled !== false && firstReach.reachable === false) {
    firstStuck = " It did not answer at the last check, so Eva uses the next model that does.";
  }
  p.body.append(
    el(
      "p",
      { class: "order-first", id: "settings-models-first", tabindex: -1 },
      first
        ? ["Answers first: ", el("strong", { text: labelOf(first) }), "." + firstStuck]
        : "No model can answer right now: every model is left out, switched off, or not ready.",
    ),
  );

  const owner = data.source === "owner";
  const when = owner ? formatDateTime(data.changed_at) : "";
  const sourceText = owner
    ? "You changed this order" +
      (CHANGED_BY_WORDS[data.changed_by] ? " " + CHANGED_BY_WORDS[data.changed_by] : "") +
      "." +
      (when ? " " + when + "." : "")
    : "This is the order in Eva’s settings file.";
  p.body.append(
    el(
      "div",
      { class: "order-source" },
      el("p", { class: "order-source-text", id: "settings-models-source", text: sourceText }),
      owner
        ? el("button", {
            class: "btn sm",
            type: "button",
            id: "settings-models-reset",
            text: "Back to the order in the file",
            attrs: { "aria-disabled": saving ? "true" : null },
            on: {
              click: () => {
                if (!saving && onReset) onReset();
              },
            },
          })
        : null,
    ),
  );

  const notes = Array.isArray(data.notes) ? data.notes.filter((t) => typeof t === "string" && t.trim()) : [];
  for (const t of notes) p.body.append(el("p", { class: "hint order-note", text: t }));

  if (actionError) {
    p.body.append(
      el(
        "div",
        { class: "order-error", id: "settings-models-error" },
        notice("danger", actionError, { title: "Not changed" }),
      ),
    );
  }
  if (saving) {
    p.body.append(el("p", { class: "hint", id: "settings-models-saving", text: "Saving the new order…" }));
  }

  const list = el("ol", {
    class: "order-list",
    attrs: {
      "aria-label": "Models in the order Eva tries them",
      "aria-busy": saving ? "true" : null,
    },
  });
  rows.forEach((row, idx) => {
    const label = labelOf(row);
    const reach = reachabilityOf(lanesData, row.id);
    const st = orderRowState(row, reach);
    const isFirst = first && row.id === first.id;
    const kindWords = plainLaneKind(row.kind_label || (reach && reach.kind) || row.kind);
    const metaParts = [kindWords];
    if (row.model) metaParts.push(row.model);
    if (row.host) metaParts.push(row.host);

    const chips = [];
    if (isFirst) chips.push(chip("Answers first", "accent"));
    if (!st.off && row.read_only) chips.push(chip("Backup, read-only", "warn"));
    chips.push(...st.chips);

    const bodyParts = [
      el("p", { class: "disclosure-desc", text: laneKindExplanation(row.kind_label || row.kind) }),
      kv([
        ["Model", row.model || ""],
        ["Fast model", row.fast_model || ""],
        ["Address", row.host || ""],
        ["Used for", purposeText(row.purposes)],
      ]),
    ];
    if (row.off_by === "config") {
      bodyParts.push(
        commandBox("eva lanes on " + row.id, {
          hint: "Run this at the computer, then restart Eva, to switch this model on.",
        }),
      );
    }

    const key = String(row.id);
    const details = el(
      "details",
      {
        class: "disclosure-row lane-row" + (st.off ? " is-disabled" : ""),
        open: Boolean(expandedLaneIds && expandedLaneIds.has(key)),
        on: {
          toggle: (ev) => {
            if (onToggleLane) onToggleLane(key, ev.currentTarget.open);
          },
        },
      },
      el(
        "summary",
        { class: "disclosure-summary lane-summary" },
        el(
          "div",
          { class: "lane-order" },
          el("span", { class: "lane-index", text: String(idx + 1) }),
          mark(st.markState),
        ),
        el(
          "div",
          { class: "row-main" },
          el("span", { class: "row-title", text: label }),
          el("span", { class: "row-meta", text: metaParts.join(" · ") }),
          st.detail ? el("span", { class: "lane-detail" + (st.quiet ? " is-quiet" : ""), text: st.detail }) : null,
        ),
        el("div", { class: "row-end lane-chips" }, chips),
      ),
      el("div", { class: "disclosure-body lane-body" }, bodyParts),
    );

    const pending = Boolean(saving);
    const actions = el(
      "div",
      {
        class: "order-actions",
        attrs: { role: "group", "aria-label": "Change the place of " + label },
      },
      row.off_by === "config"
        ? null
        : orderButton({
            text: "Use first",
            action: "first",
            lane: row.id,
            label,
            disabled: idx === 0 && row.on !== false,
            pending,
            onClick: () => onFirst && onFirst(row),
          }),
      orderButton({
        text: "Move up",
        action: "up",
        lane: row.id,
        label,
        disabled: idx === 0,
        pending,
        onClick: () => onMove && onMove(row, -1),
      }),
      orderButton({
        text: "Move down",
        action: "down",
        lane: row.id,
        label,
        disabled: idx === rows.length - 1,
        pending,
        onClick: () => onMove && onMove(row, 1),
      }),
      row.off_by === "owner"
        ? orderButton({
            text: "Bring back",
            action: "on",
            lane: row.id,
            label,
            disabled: false,
            pending,
            onClick: () => onBringBack && onBringBack(row),
          })
        : row.off_by === "config"
          ? null
          : orderButton({
              text: "Leave out",
              action: "off",
              lane: row.id,
              label,
              disabled: false,
              pending,
              onClick: () => onLeaveOut && onLeaveOut(row),
            }),
    );

    list.append(
      el(
        "li",
        {
          class: "order-row" + (isFirst ? " is-first" : ""),
          attrs: { "data-order-row": row.id },
        },
        details,
        actions,
      ),
    );
  });
  p.body.append(list);
  return p.el;
}

const ENGINE_CHOICES = [
  {
    id: "harness",
    title: "Eva Native",
    description: "Built-in tool loop over your configured REST models with approvals and clarifying questions.",
  },
  {
    id: "freehand",
    title: "Microsoft FreeHand",
    description: "Interactive FreeHand agent with ACP streaming, shell tools, and Eva MCP batteries.",
  },
  {
    id: "classic",
    title: "Classic",
    description: "Legacy single-turn model routing and action blocks.",
  },
];

export function harnessChatEngineChoices(data) {
  const avail =
    data && Array.isArray(data.available_agents) ? data.available_agents.filter((a) => a && a.id) : [];
  if (!avail.length) {
    return ENGINE_CHOICES.map((c) => ({
      ...c,
      available: true,
      ready: true,
      login_preset: null,
    }));
  }
  const fallbackDesc = new Map(ENGINE_CHOICES.map((c) => [c.id, c.description]));
  const choices = [];
  const seen = new Set();
  for (const agent of avail) {
    if (agent.supports_chat !== true) continue;
    const id = String(agent.id);
    if (seen.has(id)) continue;
    seen.add(id);
    choices.push({
      id,
      title: String(agent.label || id),
      description:
        (typeof agent.detail === "string" && agent.detail.trim()) ||
        fallbackDesc.get(id) ||
        "Connected chat agent on this server.",
      available: agent.available !== false,
      ready: Boolean(agent.ready),
      login_preset:
        typeof agent.login_preset === "string" && agent.login_preset.trim()
          ? agent.login_preset.trim()
          : null,
    });
  }
  if (!seen.has("classic")) {
    choices.push({
      id: "classic",
      title: "Classic",
      description: fallbackDesc.get("classic"),
      available: true,
      ready: true,
      login_preset: null,
    });
  }
  return choices;
}

function agentCapabilitySummary(agent) {
  const caps = [];
  if (agent.supports_chat === true) caps.push("Chat");
  if (agent.supports_plan === true) caps.push("Plan");
  if (agent.supports_runs === true) caps.push("Runs");
  return caps.join(", ");
}

function buildConnectedAgentsOverview(availableAgents) {
  const agents = Array.isArray(availableAgents) ? availableAgents.filter((a) => a && a.id) : [];
  if (!agents.length) return null;
  const installedCount = agents.filter((a) => a.available === true).length;
  const list = el("div", { class: "rows harness-agents-list" });
  for (const agent of agents) {
    const installed = agent.available === true;
    const ready = installed && agent.ready === true;
    const markState = ready ? "ok" : installed ? "warn" : "idle";
    const metaParts = [];
    if (typeof agent.detail === "string" && agent.detail.trim()) {
      metaParts.push(agent.detail.trim());
    }
    const caps = agentCapabilitySummary(agent);
    if (caps) metaParts.push(caps);
    const endNodes = [];
    if (ready) {
      endNodes.push(chip("Ready", "ok"));
    } else if (installed) {
      endNodes.push(chip("Installed", "warn"));
    } else {
      endNodes.push(chip("Not installed"));
    }
    if (installed && !ready && typeof agent.login_preset === "string" && agent.login_preset.trim()) {
      endNodes.push(
        el("a", {
          class: "btn sm quiet",
          href: "#/terminal?preset=" + encodeURIComponent(agent.login_preset.trim()),
          text: "Sign in",
        }),
      );
    }
    list.append(
      el(
        "div",
        {
          class: "row" + (installed ? "" : " is-unavailable"),
          attrs: {
            "data-available-agent": String(agent.id),
            "data-agent-installed": String(installed),
            "data-agent-ready": String(ready),
          },
        },
        mark(markState),
        el(
          "div",
          { class: "row-main" },
          el("span", { class: "row-title", text: agent.label || agent.id }),
          metaParts.length ? el("span", { class: "row-meta", text: metaParts.join(" · ") }) : null,
        ),
        el("div", { class: "row-end harness-agent-end" }, endNodes),
      ),
    );
  }
  return el("details", { class: "harness-agents-block", id: "settings-connected-agents" },
    el("summary", {}, "Agent availability", el("span", {
      class: "agents-count", text: installedCount + " of " + agents.length + " installed",
    }), icon("chevron")),
    el("p", { class: "hint", text: "An installed agent may still need a model or sign-in." }), list);
}

export const FREEHAND_PROVIDERS = [
  { id: "default", label: "Default (FreeHand active connection)" },
  { id: "vertex", label: "Google Vertex AI (gcloud ADC)" },
  { id: "openai-responses", label: "ChatGPT plan (openai-responses)" },
  { id: "openai-chat", label: "Local model (openai-chat)" },
  { id: "anthropic", label: "Anthropic API (anthropic)" },
  { id: "openai", label: "OpenAI API (openai)" },
  { id: "copilot", label: "GitHub Copilot (copilot)" },
];

export const SETTINGS_CHAT_MODES = [
  { id: "chat", label: "Chat · questions and answers" },
  { id: "freeform", label: "Freeform · autonomous tasks" },
  { id: "plan", label: "Plan · read-only" },
  { id: "build", label: "Build · edits and runs" },
];

const FREEHAND_EFFORTS = [
  { id: "low", label: "Low" },
  { id: "medium", label: "Medium" },
  { id: "high", label: "High" },
  { id: "xhigh", label: "Extra high" },
  { id: "max", label: "Max" },
];

const FREEHAND_CALLBACK_PREFIX = "http" + "://127.0.0.1:";
const FREEHAND_CALLBACK_HINT = FREEHAND_CALLBACK_PREFIX + "<port>/auth/callback?...";
const FREEHAND_CALLBACK_PLACEHOLDER = FREEHAND_CALLBACK_PREFIX + "1455/auth/callback?code=...&state=...";

/** True when `hostname` refers to this computer (loopback). */
export function isLoopbackHost(hostname) {
  const host = String(hostname || "").trim().toLowerCase();
  if (!host) return true;
  if (host === "127.0.0.1" || host === "localhost" || host === "::1" || host === "[::1]") {
    return true;
  }
  return /^127\.\d{1,3}\.\d{1,3}\.\d{1,3}$/.test(host);
}

/** Human-readable provider label for a FreeHand connection row. */
export function freehandConnectionProviderLabel(conn) {
  if (!conn || typeof conn !== "object") return "FreeHand";
  const provider = String(conn.provider || "").trim().toLowerCase();
  const authKind = String(conn.auth_kind || conn.auth || "").trim().toLowerCase();
  const id = String(conn.id || "").trim().toLowerCase();
  if (provider === "vertex" || authKind === "google" || id === "vertex") return "Vertex AI";
  if (provider === "openai-responses") {
    return authKind === "api_key" ? "OpenAI" : "ChatGPT";
  }
  if (provider === "openai") return "OpenAI";
  if (provider === "anthropic" || id === "anthropic") return "Anthropic";
  if (provider === "openai-chat" || id === "local") return "Local";
  return String(conn.name || conn.provider || conn.id || "FreeHand");
}

/**
 * Validate a pasted FreeHand remote sign-in callback URL client-side.
 * Never echoes or logs the URL or its query string in the returned error.
 */
export function validateFreehandCallbackUrl(raw) {
  const trimmed = String(raw || "").trim();
  if (!trimmed) {
    return {
      ok: false,
      error: "Paste the full " + FREEHAND_CALLBACK_HINT + " address from your browser.",
    };
  }
  if (trimmed.includes("#") || /\s/.test(trimmed)) {
    return {
      ok: false,
      error: "Callback address must be a plain " + FREEHAND_CALLBACK_HINT + " URL without spaces or fragments.",
    };
  }
  let parsed;
  try {
    parsed = new URL(trimmed);
  } catch (_err) {
    return {
      ok: false,
      error: "Callback address must start with " + FREEHAND_CALLBACK_HINT + ".",
    };
  }
  if (parsed.protocol !== "http:" || parsed.hostname !== "127.0.0.1") {
    return {
      ok: false,
      error: "Only local loopback addresses starting with " + FREEHAND_CALLBACK_PREFIX + "<port>/auth/callback are accepted.",
    };
  }
  if (parsed.username || parsed.password) {
    return {
      ok: false,
      error: "Callback address must not include credentials.",
    };
  }
  const portNum = Number(parsed.port);
  if (!parsed.port || !/^\d+$/.test(parsed.port) || !Number.isInteger(portNum) || portNum < 1 || portNum > 65535) {
    return {
      ok: false,
      error: "Callback address must include a port number on 127.0.0.1.",
    };
  }
  if (parsed.pathname !== "/auth/callback") {
    return {
      ok: false,
      error: "Callback path must be /auth/callback.",
    };
  }
  const code = parsed.searchParams.get("code");
  const stateParam = parsed.searchParams.get("state");
  if (!code || !stateParam) {
    return {
      ok: false,
      error: "Callback address is missing the sign-in query parameters (code and state).",
    };
  }
  return { ok: true, error: "" };
}

function safeConnectionDomId(raw) {
  return String(raw || "").replace(/[^A-Za-z0-9_-]/g, "_");
}

// The active FreeHand connection, and whether FreeHand may move to the ChatGPT plan when Gemini
// reaches its limit. Saved on its own, straight away, like a switch in system settings.
function buildFreehandPlanBlock({ fh, connections, activeId, chatgptSignedIn, saving, error, onToggle }) {
  const list = Array.isArray(connections) ? connections : [];
  const active =
    list.find((c) => c && activeId && String(c.id || "") === activeId) || list.find((c) => c && c.active) || null;
  const activeName = String(
    (active && (active.name || active.id)) || fh.active_connection_name || fh.active_connection || "",
  ).trim();
  let activeIsChatgpt = Boolean(fh.active_is_chatgpt);
  if (active && Object.prototype.hasOwnProperty.call(active, "chatgpt_plan")) {
    activeIsChatgpt = Boolean(active.chatgpt_plan);
  } else if (active && fh.active_connection && String(active.id || "") !== fh.active_connection) {
    activeIsChatgpt = String(active.auth_kind || "").toLowerCase() === "chatgpt";
  }
  const hasSwitch = typeof fh.switch_on_limit === "boolean";
  if (!activeName && !hasSwitch) return null;

  const block = el("div", { class: "fh-plan-block", id: "settings-freehand-plan" });
  if (activeName) {
    block.append(
      el(
        "div",
        { class: "fh-plan-active", attrs: { "data-freehand-active-name": activeName } },
        el("span", { class: "fh-plan-label", text: "Active connection" }),
        el("span", { class: "fh-plan-name", text: activeName }),
        activeIsChatgpt
          ? el("span", { class: "chip", attrs: { "data-freehand-chatgpt-plan": "true" }, text: "ChatGPT plan" })
          : null,
      ),
    );
  }
  if (hasSwitch) {
    const toggle = el("input", {
      type: "checkbox",
      id: "settings-freehand-switch-on-limit",
      checked: Boolean(fh.switch_on_limit),
      disabled: Boolean(saving),
      attrs: {
        role: "switch",
        "aria-describedby": "settings-freehand-switch-on-limit-note",
      },
      on: { change: (ev) => onToggle && onToggle(Boolean(ev.target.checked)) },
    });
    block.append(
      el(
        "label",
        { class: "plugin-check-label fh-plan-switch", attrs: { for: "settings-freehand-switch-on-limit" } },
        toggle,
        el("span", { text: "Switch to your ChatGPT plan when Gemini reaches its limit" }),
      ),
    );
    block.append(el("p", {
      class: "fh-conn-note",
      id: "settings-freehand-switch-on-limit-note",
      text: "This switch saves immediately." + (chatgptSignedIn === false ? " Sign in to ChatGPT in FreeHand to use this." : ""),
    }));
    if (error) block.append(notice("danger", error));
  }
  return block;
}

function buildFreehandConnectionsBlock({
  connections,
  activeConnection,
  activeProvider,
  chatgptSignedIn,
  switchingId,
  switchMessage,
  switchError,
  switchUnavailable,
  callbackBusy,
  callbackMessage,
  callbackError,
  isRemoteHost,
  onSwitchConnection,
  onRelayCallback,
}) {
  const list = Array.isArray(connections) ? connections.filter((c) => c && typeof c === "object") : [];
  const activeConn =
    list.find((c) => c.active) ||
    (activeConnection ? list.find((c) => c.id === activeConnection) : null) ||
    null;
  const effectiveProvider = String(
    activeProvider || (activeConn && activeConn.provider) || "",
  ).toLowerCase();
  const effectiveSignedIn =
    typeof chatgptSignedIn === "boolean"
      ? chatgptSignedIn
      : Boolean(
          list.find((c) => String(c.provider || "").toLowerCase() === "openai-responses")?.ready,
        );
  const remote =
    typeof isRemoteHost === "boolean"
      ? isRemoteHost
      : typeof window !== "undefined" && window.location
        ? !isLoopbackHost(window.location.hostname)
        : false;
  const showRemoteChatgpt =
    effectiveProvider === "openai-responses" && !effectiveSignedIn && remote;

  if (!list.length && !switchUnavailable && !switchError && !switchMessage && !showRemoteChatgpt) {
    return null;
  }

  const block = el(
    "div",
    { class: "fh-conn-block", id: "settings-freehand-connections" },
    el(
      "div",
      { class: "fh-conn-head" },
      el("h3", { class: "fh-conn-title", text: "FreeHand connections" }),
      el("p", {
        class: "hint",
        text: "Switching immediately updates the active FreeHand connection and its provider and model in Eva.",
      }),
    ),
  );

  if (list.length) {
    const rows = el("div", {
      class: "fh-conn-list",
      attrs: { role: "list", "aria-label": "FreeHand connections" },
    });
    for (const conn of list) {
      const connId = String(conn.id || conn.name || "").trim();
      const isActive = Boolean(conn.active || (activeConnection && connId === activeConnection));
      const providerLabel = freehandConnectionProviderLabel(conn);
      const displayName = String(conn.name || providerLabel).trim() || providerLabel;
      const showProviderTag = providerLabel && providerLabel.toLowerCase() !== displayName.toLowerCase();
      const readinessLabel = conn.ready
        ? "Ready"
        : String(conn.auth_kind || conn.auth || "").toLowerCase() === "api_key"
          ? "Not ready"
          : "Sign-in needed";
      const metaBits = [
        conn.model ? "Model: " + conn.model : "",
        conn.detail ? String(conn.detail).trim() : "",
      ].filter(Boolean);
      const isSwitching = Boolean(switchingId && switchingId === connId);

      rows.append(
        el(
          "div",
          {
            class: "fh-conn-row" + (isActive ? " is-active" : ""),
            attrs: {
              role: "listitem",
              "data-freehand-connection": connId,
              "data-freehand-provider": String(conn.provider || ""),
              "data-active": String(isActive),
            },
          },
          el(
            "div",
            { class: "fh-conn-main" },
            el(
              "div",
              { class: "fh-conn-title-row" },
              el("span", { class: "fh-conn-name", text: displayName }),
              showProviderTag ? el("span", { class: "fh-conn-provider", text: providerLabel }) : null,
              conn.chatgpt_plan ? chip("ChatGPT plan") : null,
              chip(readinessLabel, conn.ready ? "ok" : "warn"),
            ),
            metaBits.length ? el("span", { class: "fh-conn-meta", text: metaBits.join(" · ") }) : null,
          ),
          el(
            "div",
            { class: "fh-conn-end" },
            isActive
              ? el("span", {
                  class: "fh-conn-provider",
                  attrs: { "data-freehand-active": connId },
                  text: "Active connection",
                })
              : el("button", {
                  class: "btn sm",
                  type: "button",
                  id: "settings-fh-switch-" + safeConnectionDomId(connId),
                  disabled: Boolean(switchingId),
                  text: isSwitching ? "Switching…" : "Switch connection",
                  attrs: {
                    "data-freehand-switch": connId,
                    "aria-label": "Switch FreeHand connection to " + displayName,
                  },
                  on: { click: () => onSwitchConnection && onSwitchConnection(connId) },
                }),
          ),
        ),
      );
    }
    block.append(rows);
  }

  if (switchUnavailable) {
    block.append(
      el("p", {
        class: "fh-conn-note",
        id: "settings-freehand-switch-unavailable",
        text: "This Eva cannot switch connections from the browser yet; use `eva freehand switch <name>`.",
      }),
    );
  } else if (switchError) {
    block.append(notice("danger", switchError));
  } else if (switchMessage) {
    block.append(notice("ok", switchMessage));
  }

  if (showRemoteChatgpt) {
    const validationMsg = el("p", {
      class: "fh-conn-note",
      id: "settings-fh-callback-validation",
      hidden: true,
      attrs: { role: "alert" },
    });
    const callbackInput = el("input", {
      type: "text",
      id: "settings-fh-callback-url",
      disabled: Boolean(callbackBusy),
      placeholder: FREEHAND_CALLBACK_PLACEHOLDER,
      attrs: { autocomplete: "off", spellcheck: "false" },
      on: {
        input: () => {
          validationMsg.hidden = true;
          validationMsg.textContent = "";
        },
      },
    });
    const callbackForm = el(
      "form",
      {
        class: "fh-remote-form",
        id: "settings-fh-callback-form",
        on: {
          submit: (ev) => {
            ev.preventDefault();
            if (callbackBusy) return;
            const raw = callbackInput.value;
            const check = validateFreehandCallbackUrl(raw);
            if (!check.ok) {
              validationMsg.textContent = check.error;
              validationMsg.hidden = false;
              return;
            }
            validationMsg.hidden = true;
            validationMsg.textContent = "";
            const cleanUrl = raw.trim();
            callbackInput.value = "";
            if (onRelayCallback) onRelayCallback(cleanUrl);
          },
        },
      },
      el("label", { class: "sr-only", attrs: { for: "settings-fh-callback-url" }, text: "Callback address" }),
      callbackInput,
      el("button", {
        class: "btn sm",
        type: "submit",
        id: "settings-fh-callback-submit",
        disabled: Boolean(callbackBusy),
        text: callbackBusy ? "Relaying…" : "Complete sign-in",
      }),
    );

    block.append(
      el(
        "section",
        {
          class: "fh-remote-helper",
          id: "settings-freehand-remote-chatgpt",
          attrs: { "aria-labelledby": "settings-fh-remote-title" },
        },
        el("h4", { class: "fh-remote-title", id: "settings-fh-remote-title", text: "Remote ChatGPT sign-in" }),
        el("p", {
          class: "fh-conn-note",
          text: "You opened Eva from another computer, so your browser cannot reach the local sign-in callback on this server directly.",
        }),
        el(
          "ol",
          { class: "fh-remote-steps" },
          el(
            "li",
            { class: "fh-remote-step" },
            el("span", { text: "Start ChatGPT sign-in in Web Terminal and follow the sign-in link in your browser." }),
            el("div", null, el("a", {
              class: "btn sm",
              id: "settings-fh-remote-terminal-link",
              href: "#/terminal?preset=freehand-login-chatgpt",
              text: "Open ChatGPT sign-in in Terminal",
            })),
          ),
          el(
            "li",
            { class: "fh-remote-step" },
            el("span", {
              text:
                "When your browser redirects to " +
                FREEHAND_CALLBACK_HINT +
                " and cannot load it, copy that full address and paste it here:",
            }),
            callbackForm,
            validationMsg,
            callbackError ? notice("danger", callbackError) : null,
            callbackMessage ? notice("ok", callbackMessage) : null,
          ),
        ),
      ),
    );
  }

  return block;
}

function buildHarnessPanel(props, preview = false) {
  const {
    loading = false,
    unavailable = false,
    error = "",
    data = null,
    draft = null,
    saving = false,
    savedMessage = "",
    saveError = "",
    installingBatteries = false,
    batteriesResult = null,
    batteriesError = "",
    freehandConnections = null,
    freehandActiveConnection = "",
    freehandActiveProvider = "",
    freehandChatgptSignedIn = null,
    freehandSwitchingId = "",
    freehandSwitchMessage = "",
    freehandSwitchError = "",
    freehandSwitchUnavailable = false,
    freehandCallbackBusy = false,
    freehandCallbackMessage = "",
    freehandCallbackError = "",
    freehandLimitSaving = false,
    freehandLimitError = "",
    isRemoteHost = undefined,
    onChangeDraft,
    onSave,
    onInstallBatteries,
    onSwitchFreehandConnection,
    onRelayFreehandCallback,
    onToggleFreehandSwitchOnLimit,
    onRetry,
  } = props || {};
  const p = panel(!props || unavailable ? "Models & accounts" : "Chat defaults", {
    id: "settings-harness-panel",
    actions: [el("a", { id: "settings-manage-models", class: "btn link", href: "#/models" }, "Open Models", icon("forward"))],
  });
  p.el.dataset.level = "chat";
  p.body.append(el("p", { class: "hint",
    text: !props || unavailable
      ? "Open Models to manage accounts, sign-ins and model choices."
      : "Set the agent and mode for Chat. In Work, choose an agent and preset at launch.",
  }));
  if (!props || unavailable) return p.el;

  if (loading && !data) {
    p.body.append(skeleton(4, "chat engine settings"));
    return p.el;
  }

  if (error && !data) {
    p.body.append(
      notice("danger", error, {
        title: "Could not load chat engine settings",
        actions: onRetry
          ? [el("button", { class: "btn sm primary", type: "button", text: "Try again", on: { click: onRetry } })]
          : [],
      }),
    );
    return p.el;
  }

  if (!data) return p.el;

  const fh = data.freehand && typeof data.freehand === "object" ? data.freehand : {};
  const localLanes = Array.isArray(data.local_lanes) ? data.local_lanes : [];
  const formState =
    draft && typeof draft === "object"
      ? draft
      : {
          chat_engine: data.chat_engine || "harness",
          chat_mode: data.chat_mode || "chat",
          provider: fh.provider || "openai-responses",
          model: fh.model || "",
          effort: fh.effort || "medium",
          local_lane: fh.local_lane || "",
          enable_thinking: fh.enable_thinking !== false,
        };

  const updateField = (field, value) => {
    if (onChangeDraft) onChangeDraft(field, value);
  };

  // Preserve a previously chosen agent even if it is absent from the latest
  // inventory. A select would otherwise display the first available option.
  const engineChoices = harnessChatEngineChoices(data);
  const selected = engineChoices.find(item => item.id === formState.chat_engine);
  const unavailableAgent = !selected?.available;
  const engine = el("select", {
    id: "settings-chat-engine", disabled: saving,
    attrs: { "aria-describedby": "settings-engine-hint" },
    on: { change: event => updateField("chat_engine", event.target.value) },
  }, !selected ? el("option", {
    value: formState.chat_engine, selected: true, disabled: true, text: formState.chat_engine + " · Unavailable",
  }) : null, engineChoices.map(choice => el("option", {
    value: choice.id, selected: choice === selected, disabled: !choice.available,
    attrs: { "data-engine-choice": choice.id }, title: choice.description,
    text: choice.title + (!choice.available ? " · Unavailable" : !choice.ready ? " · Check setup" : ""),
  })));
  const unavailableMode = !SETTINGS_CHAT_MODES.some(opt => opt.id === formState.chat_mode);
  const mode = el("select", {
    id: "settings-chat-mode", disabled: saving,
    attrs: { "aria-describedby": "settings-engine-hint" },
    on: { change: event => updateField("chat_mode", event.target.value) },
  }, unavailableMode ? el("option", {
    value: formState.chat_mode, selected: true, disabled: true, text: formState.chat_mode + " · Unavailable",
  }) : null, SETTINGS_CHAT_MODES.map(opt => el("option", {
    value: opt.id, selected: opt.id === formState.chat_mode, text: opt.label,
  })));
  const hint = unavailableAgent ? "This agent is unavailable. Choose an installed Chat agent before saving."
    : unavailableMode ? "This mode is unavailable. Choose a Chat mode before saving."
    : selected.id === "freehand" ? "FreeHand can run commands without asking. Review its settings below."
    : selected.id === "omp" ? "Use Work for OMP file edits. Chat tool access depends on the account."
    : selected.id === "pi" ? "Pi is available in Chat with a shared model or its own sign-in."
    : "Tools and approvals depend on the agent and project.";
  p.body.append(
    el("div", { class: "settings-engine-fields" },
      el("div", { class: "field" }, el("label", { class: "field-label", htmlFor: engine.id, text: "Chat agent" }), engine),
      el("div", { class: "field" }, el("label", { class: "field-label", htmlFor: mode.id, text: "Default chat mode" }), mode)),
    el("p", { class: "hint", id: "settings-engine-hint", text: hint }),
  );

  const freehandPanel = el("details", {
    class: "wf-freehand", id: "settings-freehand",
    open: formState.chat_engine === "freehand" || Boolean(freehandSwitchError || freehandCallbackError || freehandLimitError ||
      installingBatteries || batteriesError || batteriesResult),
  }, el("summary", {}, "FreeHand account, provider & model", icon("chevron")));
  p.body.append(freehandPanel);
  // Readiness belongs to individual connections. A local provider can be
  // usable without a sign-in, and Vertex setup says nothing about ChatGPT.
  const statusLine = fh.status_line || (fh.available ? "FreeHand installed" : "FreeHand not installed");
  const capabilities = fh.available ? [
    fh.version && !statusLine.includes(fh.version) && "Version " + fh.version,
    fh.has_acp ? "ACP available" : "ACP unavailable",
    fh.vertex_configured && "Vertex AI ready to try with gcloud ADC",
    typeof fh.batteries_installed === "boolean" && (fh.batteries_installed ? "Tools installed" : "Tools not installed"),
  ].filter(Boolean) : [];
  freehandPanel.append(el("div", { id: "settings-freehand-status" },
    el("p", { class: "hint", text: statusLine }),
    capabilities.length ? el("p", { class: "hint", text: capabilities.join(" · ") }) : null,
  ));

  const effectiveConnections =
    Array.isArray(freehandConnections) && freehandConnections.length
      ? freehandConnections
      : Array.isArray(fh.connections)
        ? fh.connections
        : [];
  const activeId = freehandActiveConnection || fh.active_connection || "";
  const example = preview || fh.sign_in_preview === true;
  const chatgptSignedIn =
    typeof freehandChatgptSignedIn === "boolean"
      ? freehandChatgptSignedIn
      : typeof fh.chatgpt_signed_in === "boolean"
        ? fh.chatgpt_signed_in
        : null;
  const limitBlock = buildFreehandPlanBlock({
    fh,
    connections: effectiveConnections,
    activeId,
    chatgptSignedIn,
    saving: freehandLimitSaving,
    error: freehandLimitError,
    onToggle: onToggleFreehandSwitchOnLimit,
  });
  if (limitBlock) {
    freehandPanel.append(limitBlock);
  }

  const connectionsBlock = buildFreehandConnectionsBlock({
    connections: effectiveConnections,
    activeConnection: freehandActiveConnection || fh.active_connection || "",
    activeProvider: freehandActiveProvider || fh.provider || "",
    chatgptSignedIn:
      typeof freehandChatgptSignedIn === "boolean"
        ? freehandChatgptSignedIn
        : typeof fh.chatgpt_signed_in === "boolean"
          ? fh.chatgpt_signed_in
          : null,
    switchingId: freehandSwitchingId,
    switchMessage: freehandSwitchMessage,
    switchError: freehandSwitchError,
    switchUnavailable: freehandSwitchUnavailable,
    callbackBusy: freehandCallbackBusy,
    callbackMessage: freehandCallbackMessage,
    callbackError: freehandCallbackError,
    isRemoteHost: example ? false : isRemoteHost,
    onSwitchConnection: onSwitchFreehandConnection,
    onRelayCallback: example ? null : onRelayFreehandCallback,
  });
  if (connectionsBlock) {
    freehandPanel.append(connectionsBlock);
  }

  if ((!fh.available || !fh.has_acp) && typeof fh.install_hint === "string" && fh.install_hint.trim()) {
    freehandPanel.append(
      el(
        "div",
        { class: "harness-hint-box" },
        notice(
          "warn",
          fh.available
            ? "This FreeHand version does not include ACP streaming yet. Upgrade with the command below."
            : "FreeHand is not installed on this computer yet. Install it with the command below.",
        ),
        commandBox(fh.install_hint.trim()),
      ),
    );
  }

  // Provider, local model, model name, effort, thinking toggle
  const providerSelect = el(
    "select",
    {
      id: "settings-freehand-provider",
      disabled: Boolean(saving),
      on: { change: (ev) => updateField("provider", ev.target.value) },
    },
    FREEHAND_PROVIDERS.map((opt) =>
      el("option", {
        value: opt.id,
        text: opt.label,
        selected: formState.provider === opt.id,
      }),
    ),
  );

  const localLaneOptions = [
    el("option", {
      value: "",
      text: localLanes.length ? "Choose a local model server…" : "No local model servers configured",
      selected: !formState.local_lane,
    }),
    ...localLanes.map((item) => {
      const label =
        (item.label || item.id) +
        (item.model ? " · " + item.model : "") +
        (item.reachable ? " (ready)" : " (offline)");
      return el("option", {
        value: item.id,
        text: label,
        selected: formState.local_lane === item.id,
      });
    }),
  ];
  const localLaneSelect = el(
    "select",
    {
      id: "settings-freehand-local-lane",
      disabled: Boolean(saving),
      on: { change: (ev) => updateField("local_lane", ev.target.value) },
    },
    localLaneOptions,
  );

  const modelListId = "settings-freehand-models-list";
  const modelSuggestions = Array.isArray(fh.models) ? fh.models.filter(Boolean) : [];
  const modelDatalist = modelSuggestions.length
    ? el(
        "datalist",
        { id: modelListId },
        modelSuggestions.map((m) => el("option", { value: String(m) })),
      )
    : null;

  const modelInput = el("input", {
    type: "text",
    id: "settings-freehand-model",
    value: formState.model || "",
    disabled: Boolean(saving),
    placeholder: "Leave blank for provider default",
    attrs: {
      autocomplete: "off",
      spellcheck: "false",
      ...(modelDatalist ? { list: modelListId } : {}),
    },
    on: { input: (ev) => updateField("model", ev.target.value) },
  });

  const effortSelect = el(
    "select",
    {
      id: "settings-freehand-effort",
      disabled: Boolean(saving),
      on: { change: (ev) => updateField("effort", ev.target.value) },
    },
    FREEHAND_EFFORTS.map((opt) =>
      el("option", {
        value: opt.id,
        text: opt.label,
        selected: formState.effort === opt.id,
      }),
    ),
  );

  const grid = el(
    "div",
    { class: "harness-config-grid" },
    el(
      "div",
      { class: "field" },
      el("label", { class: "field-label", attrs: { for: "settings-freehand-provider" }, text: "FreeHand provider" }),
      providerSelect,
    ),
    el(
      "div",
      { class: "field" },
      el("label", { class: "field-label", attrs: { for: "settings-freehand-local-lane" }, text: "Local model" }),
      localLaneSelect,
    ),
    el(
      "div",
      { class: "field" },
      el("label", { class: "field-label", attrs: { for: "settings-freehand-model" }, text: "Model override" }),
      modelInput,
      modelDatalist,
    ),
    el(
      "div",
      { class: "field" },
      el("label", { class: "field-label", attrs: { for: "settings-freehand-effort" }, text: "Reasoning effort" }),
      effortSelect,
    ),
  );

  freehandPanel.append(grid);

  freehandPanel.append(
    el(
      "div",
      { class: "plugin-setup-checks" },
      el(
        "label",
        { class: "plugin-check-label", attrs: { for: "settings-freehand-thinking" } },
        el("input", {
          type: "checkbox",
          id: "settings-freehand-thinking",
          checked: Boolean(formState.enable_thinking),
          disabled: Boolean(saving),
          on: { change: (ev) => updateField("enable_thinking", ev.target.checked) },
        }),
        el("span", { text: "Enable model thinking summaries" }),
      ),
    ),
  );

  if (saveError) p.body.append(notice("danger", saveError));
  else if (savedMessage) p.body.append(notice("ok", savedMessage));

  const tools = freeHandTools({
    settings: data, id: "settings-freehand-install-batteries", busy: installingBatteries,
    result: batteriesResult, error: batteriesError, onInstall: () => onInstallBatteries?.(),
  });
  if (tools) freehandPanel.append(tools);

  p.body.append(
    el(
      "div",
      { class: "harness-actions" },
      el("button", {
        class: "btn sm primary",
        type: "button",
        id: "settings-harness-save",
        disabled: Boolean(saving || unavailableAgent || unavailableMode),
        text: saving ? "Saving…" : "Save Chat defaults",
        on: { click: () => onSave && onSave() },
      }),
    ),
  );
  if (data.agent_setup?.os !== "windows") freehandPanel.append(
    el("div", { class: "harness-actions" },
      el("span", { class: "hint", text: example ? "Example Terminal presets. No sign-in occurs." : "Sign in through Terminal" }),
      el("a", {
        class: "btn sm quiet",
        id: "settings-freehand-login-vertex",
        href: "#/terminal?preset=freehand-login-vertex",
        text: "Vertex AI", attrs: { "aria-label": "Sign in to Vertex AI in Terminal" },
      }),
      el("a", {
        class: "btn sm quiet",
        id: "settings-freehand-login-chatgpt",
        href: "#/terminal?preset=freehand-login-chatgpt",
        text: "ChatGPT", attrs: { "aria-label": "Sign in to ChatGPT in Terminal" },
      }),
      el("a", {
        class: "btn sm quiet",
        id: "settings-freehand-login-anthropic",
        href: "#/terminal?preset=freehand-login-anthropic",
        text: "Anthropic", attrs: { "aria-label": "Sign in to Anthropic in Terminal" },
      }),
    ),
  );

  const inventory = buildConnectedAgentsOverview(data.available_agents);
  if (inventory) p.body.append(inventory);
  p.body.append(watchSettings());
  return p.el;
}

function buildFirstStepsPanel(checks, deviceReadiness) {
  const p = panel("Setup guide", { id: "settings-setup-panel" });
  p.el.dataset.level = "chat";
  p.body.append(
    el(
      "div",
      { class: "settings-setup-row" },
      el("p", { class: "hint", text: "Connect a model, choose an agent or open a project." }),
      el("a", { class: "btn link", id: "settings-first-steps-link", href: "#/first-steps" }, "Open First steps", icon("forward")),
    ),
  );
  if (deviceReadiness) p.body.append(el("div", { class:"settings-setup-row" },
    el("p", { class:"hint",text:"Review folder, browser and remote access on this computer." }),
    el("button", { class:"btn",type:"button",text:"Check permissions",on:{click:()=>deviceChecks()} })));
  if (checks) p.body.append(offlineChecks(checks));
  return p.el;
}

function buildAboutPanel(health) {
  const p = panel("About", { id: "settings-about-panel" });
  p.el.dataset.level = "chat";
  const version = (health && health.version) || "Unknown";
  const service = (health && health.service) || "eva-d";
  p.body.append(
    kv([
      ["Version", version],
      ["Service", service],
    ]),
  );
  return p.el;
}

function buildMaintenancePanel({ loading, data, unavailable, health }) {
  const p = panel("Maintenance & updates", { id: "settings-maintenance-panel" });
  p.el.dataset.level = "chat";
  if (loading && !data && !unavailable) {
    p.body.append(skeleton(3, "maintenance status"));
    return p.el;
  }
  const fallbackText = "Unavailable on this server";
  const currentVersion = (data && data.current_version) || (health && health.version) || "Unknown";
  const platform = (data && data.platform) || fallbackText;
  if (trialPage) {
    p.body.append(
      kv([["Current version", currentVersion], ["Platform", platform]]),
      el("p", { class: "hint", text: "Save any work you want to keep before stopping this trial. Each launch starts in a fresh temporary folder." }),
    );
    return p.el;
  }
  const installMode = (data && data.install_mode) || fallbackText;
  const dataDir = (data && data.data_dir) || fallbackText;
  const configPath = (data && data.config_path) || fallbackText;
  const backupHint =
    (data && data.backup_hint) ||
    "Run 'eva update --check' in a terminal to check for newer releases.";

  p.body.append(
    kv([
      ["Current version", currentVersion],
      ["Platform", platform],
      ["Install mode", installMode],
      ["Data folder", dataDir],
      ["Config path", configPath],
      ["Backup hint", backupHint],
    ]),
    el(
      "div",
      { class: "maintenance-commands" },
      commandBox("eva update --check", {
        hint: "Check for a newer release without installing.",
      }),
      commandBox("eva doctor", {
        hint: "Run a quick check on local tools and setup.",
      }),
      commandBox("eva shortcut", {
        hint: "Create or refresh the desktop app shortcut.",
      }),
    ),
  );
  return p.el;
}

let settingsActiveCategory = "general";

// Keep drafts in this signed-in tab, one per destination. No implicit global target.
function newMemoryPanel() {
  return {
    mounted: null, loading: false, saving: false, failure: "", notice: "",
    config: null, scopes: [], selected: "", drafts: new Map(), query: "",
    entries: [], fetching: false, serial: 0, pending: 0, confirm: "", next: null,
    preview: null, previewSeq: 0, expanded: "", missing: new Set(),
  };
}

let memoryPanelState = newMemoryPanel();

export function clearSettingsSession() {
  clearMessaging();
  closeRemoteMemory();
  document.getElementById("folder-picker-dialog")?.close();
  clearDraftSecrets();
  clearTimeout(memoryPanelState.pending);
  memoryPanelState = newMemoryPanel();
  settingsActiveCategory = "general";
  secretsPanelState = newSecretsPanel();
}

function buildMemoryPanel(returning, features = []) {
  const canGroup = features?.includes("memory_consolidation");
  const remoteMemory = features?.includes("paired_project_memory");
  const panelView = panel("Memory & Best Practices", { id: "settings-memory-panel" });
  panelView.el.dataset.level = "chat";
  const st = memoryPanelState;
  st.panel = panelView.el;
  const content = el("div", { class: "memory-panel-content" });
  panelView.body.append(content);
  const scope = () => st.scopes.find((item) => item.id === st.selected);
  const active = () => memoryPanelState === st;
  const folderKey = (path) => path?.startsWith("/") ? path :
    (path || "").replace(/^\\\\\?\\/, "").replaceAll("\\", "/").toLowerCase();
  const action = (text, click, style = "btn sm", disabled = false) =>
    el("button", { class: style, type: "button", text, disabled: st.saving || disabled, on: { click } });
  const status = (text) => el("p", { class: "hint", attrs: { role: "status" }, text });

  // App updates may remount Settings while an earlier request is running.
  const redraw = () => { if (active()) st.mounted?.(); };
  const failed = (err) => {
    st.failure = err?.message || "Could not update memory. Try again.";
    st.notice = "";
  };

  function showEntries() {
    const rows = content.querySelector(".memory-entries-list");
    if (!rows) return;
    clear(rows);
    if (st.fetching && !st.entries.length) return rows.append(status("Looking up notes…"));
    if (!st.entries.length) return rows.append(status(st.query ? "No matching notes here." : "No notes here yet."));
    for (const note of st.entries) {
      const rate = (vote) => save(() => rateMemoryEntry(note.id, vote), "Feedback saved.");
      const deficit = (note.unhelpful_count || 0) - (note.helpful_count || 0);
      const controls = st.confirm === note.id
        ? [action("Cancel", () => { st.confirm = ""; redraw(); }),
           action("Delete note", () => save(() => deleteMemoryEntry(note.id), "Note deleted."), "btn sm danger")]
        : [action("Helpful " + (note.helpful_count || 0), () => rate(true), "btn sm quiet"),
           action("Unhelpful " + (note.unhelpful_count || 0), () => rate(false), "btn sm quiet"),
           action("Delete", () => { st.confirm = note.id; redraw(); }, "btn sm quiet")];
      rows.append(el("article", { class: "memory-entry-card" },
        el("div", { class: "memory-entry-head" },
          chip(note.kind), el("strong", { text: note.title }),
          el("div", { class: "memory-entry-actions" }, ...controls)),
        el("p", { class: "memory-entry-body", text: note.body }),
        deficit > 0 && el("small", { class: "memory-skipped", text: "Skipped in recall. " +
          (deficit === 1 ? "Choose Helpful to undo." : "Choose Helpful " + deficit + " times to undo.") })));
    }
    if (st.next !== null) rows.append(action(st.fetching ? "Loading…" : "Show more",
      () => refreshEntries(0, st.next), "btn sm", st.fetching));
  }

  function refreshEntries(delay = 0, offset = 0) {
    clearTimeout(st.pending);
    const serial = ++st.serial;
    if (!offset) {
      st.entries = [];
      st.next = null;
    }
    st.fetching = Boolean(scope());
    st.confirm = "";
    if (!st.fetching) return;
    // Search updates the list only, preserving focus and the insertion point.
    if (content.isConnected) showEntries();
    st.pending = setTimeout(async () => {
      if (!active() || serial !== st.serial) return;
      try {
        const data = await fetchMemoryEntries({ scope: st.selected, q: st.query, limit: 50, offset });
        if (serial !== st.serial || !active()) return;
        const seen = new Set(st.entries.map(n => n.id));
        const entries = (data?.entries || []).filter(row => row.scope_id === st.selected && !seen.has(row.id));
        st.entries.push(...entries);
        st.next = Number.isSafeInteger(data?.next_offset) && data.next_offset > offset ? data.next_offset : null;
      } catch (err) {
        if (serial !== st.serial || !active()) return;
        failed(err);
      }
      st.fetching = false;
      if (content.isConnected && !st.failure) showEntries();
      else redraw();
    }, delay);
  }

  // Loading the preview must not replace the search field or unsaved note.
  function showRecall() {
    const details = content.querySelector("#memory-recall");
    const area = details?.querySelector(".memory-recall-body");
    if (!area || !details.open || !canGroup) return;
    clear(area);
    const info = st.preview;
    if (!info || info.scope_id !== st.selected) {
      area.append(status("Checking repeated notes…"));
      return;
    }
    if (info.failed) {
      area.append(status("Couldn’t load the preview."), action("Try again", preview));
      return;
    }
    const { eligible_count: count, after_count: grouped, repeated_count: repeats } = info;
    const outcome = repeats
      ? count + " eligible lines · " + grouped + " after grouping"
      : count ? "No repeated lines among eligible notes." : info.marked_count
        ? "No automatically saved lines qualify for recall." : "No automatically saved lines to group.";
    if (info.marked_count >= 100) area.append(status("100 marked notes saved. Remove a marked note to make room for a new one."));
    const checkbox = el("input", { id: "memory-group-marked", type: "checkbox",
      checked: info.enabled, disabled: st.saving, on: { change: event => {
        if (info.scope_id !== st.selected || st.preview !== info) return;
        const value = event.target.checked;
        save(async () => {
          const updated = await memoryConsolidation(info.scope_id, value);
          if (updated?.scope_id !== info.scope_id || updated.enabled !== value) {
            throw new Error("Couldn’t confirm grouping. Reload to check this location.");
          }
        }, value ? "Repeated lines will be recalled once." : "Grouping is off. All originals stay saved.");
      } } });
    area.append(status(outcome),
      el("label", { class: "memory-toggle-row" }, checkbox,
        el("span", { class: "memory-toggle-copy" },
          el("span", { class: "memory-toggle-title", text: "Group repeated notes" }),
          el("span", { class: "memory-toggle-desc", text:
            "Use one copy of matching, automatically saved lines in this location. Originals and manual notes stay intact." }))));
    for (const group of info.groups) {
      area.append(el("div", { class: "memory-preview-row" }, chip(group.kind),
        el("span", { text: group.body }), el("span", { class: "hint", text: group.count + " → 1" })));
    }
  }

  async function preview() {
    if (!canGroup || !scope() || !active() || st.expanded !== st.selected) return;
    const id = st.selected;
    const seq = ++st.previewSeq;
    st.preview = null;
    showRecall();
    try {
      const info = await memoryConsolidation(id);
      if (seq !== st.previewSeq || !active() || st.selected !== id) return;
      if (info?.scope_id !== id || !Array.isArray(info.groups) || typeof info.enabled !== "boolean") {
        throw new Error("Unexpected preview");
      }
      st.preview = info;
    } catch {
      if (seq !== st.previewSeq || !active() || st.selected !== id) return;
      st.preview = { scope_id: id, failed: true };
    }
    st.renderRecall?.();
  }

  function selectLocation(id) {
    ++st.previewSeq;
    st.expanded = "";
    st.preview = null;
    st.selected = id;
    st.failure = st.notice = st.query = "";
    refreshEntries();
    redraw();
  }

  async function refresh() {
    st.loading = true;
    try {
      const result = await fetchMemoryScopes();
      if (!active()) return;
      st.config = result.config || await fetchMemoryConfig();
      st.scopes = result.scopes || [];
      // Reuse the local project list. A saved path may outlive its folder.
      if (!st.saving && st.scopes.some(s => s.kind === "folder")) {
        const scopes = st.scopes;
        fetchProjects().then(({ projects }) => {
          if (!active() || scopes !== st.scopes) return;
          st.missing = new Set((projects || []).filter(p => p.folder_exists === false).map(p => folderKey(p.folder)));
          const warning = st.panel.querySelector(".memory-missing");
          if (warning) warning.hidden = !st.missing.has(folderKey(scope()?.path));
        }).catch(() => {});
      }
      if (!scope()) {
        if (st.selected) throw new Error("That memory location is no longer available. Choose another location.");
        st.selected = st.scopes.find((s) => s.enabled && s.kind === "folder")?.id || "global";
      }
      refreshEntries();
      preview();
    } catch (err) {
      failed(err);
    } finally {
      st.loading = false;
      redraw();
    }
  }

  async function save(change, success) {
    if (!active() || st.saving) return;
    st.saving = true;
    st.failure = st.notice = "";
    redraw();
    try {
      await change();
      if (!active()) return;
      st.notice = success;
      await refresh();
    } catch (err) {
      failed(err);
    } finally {
      st.saving = false;
      redraw();
    }
  }

  function browse() {
    if (!active() || !content.isConnected) return;
    // Open immediately. A background settings refresh can replace this button
    // while projects load, but the folder picker belongs to the whole page.
    openFolderPickerDialog({
      title: "Add folder memory", confirmLabel: "Use this folder",
      allowMachines: true, loadProjects: fetchProjects,
      onPickPaired: remoteMemory ? (path, machine) => { if (active()) reviewRemoteMemory(path, machine); } : null,
      onPick(path, machine) {
        if (!active()) return;
        const full = machine && machine !== "local" ? machine + ":" + path : path;
        save(async () => {
          const existing = st.scopes.find((s) => s.path === full || (!machine || machine === "local") &&
            folderKey(s.path) === folderKey(full));
          const chosen = existing || (await bindMemoryScope({ path: full, enabled: true, auto_practices: false })).scope;
          if (!chosen?.id || chosen.kind !== "folder") throw new Error("The folder could not be selected.");
          st.selected = chosen.id;
          st.expanded = "";
          st.preview = null;
          st.query = "";
        }, "Folder selected.");
      },
    });
  }

  function render() {
    clear(content);
    if (st.failure) content.append(notice("danger", st.failure), action("Reload", () => { st.failure = ""; refresh(); }));
    else if (st.notice) content.append(status(st.notice));
    if (!st.config) {
      if (!st.failure) content.append(status("Loading memory locations…"));
      return;
    }
    const current = scope();
    const picker = el("select", {
      id: "memory-location", disabled: st.saving, title: current?.path, attrs: { "aria-label": "Memory location" },
      on: { change: (event) => selectLocation(event.target.value) },
    }, st.scopes.map((item) => el("option", {
      value: item.id, selected: item.id === st.selected,
      text: (item.id === "global" ? "All projects" : (item.path?.length > 24 ? item.label + " · " : "") + item.path) +
        (item.enabled ? "" : " · Off"),
    })));
    const addFolder = action("Add folder", browse, "btn");
    addFolder.id = "memory-browse-folder-btn";
    content.append(el("div", { class: "memory-bind-row" }, picker, addFolder));
    if (!current) return;
    const global = current.id === "global";
    const place = global ? "All projects" : current.path;
    const remote = !global && /^[^/:\\]+:(?:\/|[a-z]:)/i.test(place) && !/^[a-z]:\//i.test(place);
    const configure = (patch) => save(() => saveMemoryConfig({ ...st.config, ...patch }), "Preferences saved.");
    const update = (patch) => save(() => bindMemoryScope({
      path: current.path, label: current.label, enabled: current.enabled,
      auto_practices: current.auto_practices, ...patch,
    }), "Folder preferences saved.");
    const toggle = (title, desc, value, change) => el("label", { class: "memory-toggle-row" },
      el("input", { type: "checkbox", checked: value, disabled: st.saving,
        on: { change: (event) => change(event.target.checked) } }),
      el("span", { class: "memory-toggle-copy" },
        el("span", { class: "memory-toggle-title", text: title }),
        el("span", { class: "memory-toggle-desc", text: desc })));
    if (remote && remoteMemory) {
      const i = place.indexOf(":");
      content.append(action("Check remote memory", () => { if (active()) reviewRemoteMemory(place.slice(i + 1), place.slice(0, i)); }));
    }
    if (!remote && !global) content.append(el("p", {
      class: "memory-missing hint", hidden: !st.missing.has(folderKey(place)),
      text: "Folder unavailable. You can still review or delete notes. Enabled notes apply again if this path is reused.",
    }));
    content.append(el("div", { class: "memory-toggle-list" },
      toggle(global ? "Share notes across projects" : remote ? "Keep reference notes on this computer" : "Use notes for this folder",
        remote ? "The paired computer has its own memory and cannot read these notes." :
          global ? "Turning this off keeps saved notes." : "Notes stay with this folder path, even when off.",
        current.enabled, (enabled) => global ? configure({ global_memory_enabled: enabled }) : update({ enabled })),
      current.enabled && !remote && toggle("Save marked decisions",
        "Start with “Decision:”, “Constraint:”, “Procedure:” or “Lesson:”. Only the first line is saved.",
        current.auto_practices, (checked) => global ? configure({ auto_best_practices: checked }) : update({ auto_practices: checked })),
      global && toggle("Start new projects with folder memory",
        "Keep notes separate by default. Existing folder preferences stay in place.",
        st.config.folder_memory_default, (checked) => configure({ folder_memory_default: checked }))));
    const actions = el("div", { class: "memory-note-actions" });
    content.append(actions);
    if (canGroup) {
      const details = el("details", { id: "memory-recall", open: st.expanded === current.id,
        on: { toggle: event => {
          const target = event.currentTarget;
          if (!target.isConnected || current.id !== st.selected || !active()) return;
          const previous = st.expanded;
          st.expanded = target.open ? current.id : "";
          if (st.expanded && previous !== st.expanded) preview();
        } } },
        el("summary", {}, "Recall preview", icon("chevron")),
        el("div", { class: "memory-recall-body" }));
      actions.append(details);
      showRecall();
    }
    const draft = st.drafts.get(current.id) || { kind: "decision", title: "", body: "", open: !current.entry_count };
    st.drafts.set(current.id, draft);
    const kind = el("select", { disabled: st.saving, attrs: { "aria-label": "Note type" },
      on: { change: (event) => { draft.kind = event.target.value; } } },
      ["decision", "constraint", "procedure", "lesson"].map((k) =>
        el("option", { value: k, text: k[0].toUpperCase() + k.slice(1), selected: k === draft.kind })));
    const warning = el("p", { class: "hint", hidden: true, attrs: { role: "alert" } });
    const compose = el("details", { id: "memory-compose", open: draft.open,
      on: { toggle: event => { if (event.currentTarget.isConnected) draft.open = event.currentTarget.open; } },
    }, el("summary", {}, "Add note", icon("chevron")));
    const warn = (message) => {
      compose.open = true;
      warning.textContent = message + " ";
      warning.append(credentialSettingsLinks());
      warning.hidden = false;
    };
    const isPrivate = (value) => value.includes(":L$$") || detectSecrets(value).length > 0;
    const search = el("input", { type: "search", placeholder: "Find a note here", value: st.query,
      attrs: { "aria-label": "Search memory entries" },
      on: { input: (event) => {
        if (isPrivate(event.target.value)) {
          clearTimeout(st.pending);
          warn("Remove secrets before searching notes.");
          return;
        }
        warning.hidden = true;
        st.query = event.target.value;
        refreshEntries(160);
      } },
    });
    attachPastedSecretGuard({ inputEl: search, onWarn: () => warn("Remove secrets before searching notes.") });
    const field = (tag, key, label, max) => {
      const input = el(tag, {
        placeholder: label, value: draft[key], disabled: st.saving, required: true,
        maxLength: max, attrs: { "aria-label": label },
        on: { input: (event) => { draft[key] = event.target.value; warning.hidden = true; } },
      });
      attachPastedSecretGuard({ inputEl: input, onWarn: warn });
      return input;
    };
    const add = (event) => {
      event.preventDefault();
      if (!draft.title.trim() || !draft.body.trim() || current.id !== st.selected) return;
      if ([draft.title, draft.body].some(isPrivate)) {
        warn("Remove secrets and protected placeholders before saving a note.");
        return;
      }
      save(async () => {
        await recordMemoryEntry({ ...draft, scope_id: current.id });
        st.drafts.delete(current.id);
        st.query = "";
      }, remote ? "Reference note saved on this computer." : "Note saved to " + place + ".");
    };
    compose.append(
      el("form", { class: "memory-add-box", on: { submit: add } },
        el("strong", { class: "memory-destination", text: (remote ? "Save on this computer for " : "Save to ") + place }),
        el("div", { class: "memory-add-row" }, kind, field("input", "title", "Short title", 160)),
        field("textarea", "body", "What should Eva remember?", 1800),
        warning,
        el("button", { type: "submit", class: "btn primary", disabled: st.saving, text: "Save note" })));
    actions.append(compose);
    content.append(
      search,
      el("div", { class: "memory-entries-list" }),
      el("p", { class: "hint" }, "For an optional external graph, see ",
        el("a", { class: "link", href: "#/plugins", text: "NeptuneMemory in Plugins" }), "."));
    if (content.isConnected || typeof document !== "undefined" && typeof content.querySelector === "function") showEntries();
  }

  st.mounted = render;
  st.renderRecall = showRecall;
  render();
  if ((!st.config || returning) && !st.loading && !st.saving && typeof fetch === "function") refresh();
  return panelView.el;
}

function newSecretsPanel() {
  return {
    loading: false, saving: false, revision: 0, mounted: null,
    error: "", notice: "",
    config: { mode: "auto", restore_in_tools: true, vaulted_count: 0 },
  };
}

let secretsPanelState = newSecretsPanel();

function buildSecretsPanel() {
  const p = panel("Pasted secrets protection", { id: "settings-secrets-panel" });
  p.el.dataset.level = "chat";
  const content = el("div", { class: "memory-panel-content" });
  p.body.append(content);

  const st = secretsPanelState;
  const renderInner = () => {
    clear(content);
    content.append(
      el("p", {
        class: "muted",
        text: "Eva hides recognized secrets before sending a prompt. Your tab and the Eva host keep the originals in memory until cleared or restarted. Detection can miss secrets.",
      }),
    );
    if (st.error) content.append(notice("danger", st.error));
    else if (st.notice) content.append(notice("ok", st.notice));

    const modeSelect = customSelect({
      id: "secrets-mode-select",
      ariaLabel: "Pasted secrets protection mode",
      value: st.config.mode || "auto",
      disabled: Boolean(st.saving),
      options: [
        { value: "auto", label: "Auto (hide pasted & incoming secrets)" },
        { value: "on", label: "Always hide & scrub known secrets" },
        { value: "off", label: "Off (send pasted text verbatim)" },
      ],
      onChange: async (nextMode) => {
        const prev = st.config.mode;
        st.config = { ...st.config, mode: nextMode };
        st.revision++;
        st.saving = true;
        st.error = "";
        st.notice = "";
        st.mounted?.();
        try {
          const saved = await saveSecretsConfig({
            mode: nextMode,
            restore_in_tools: st.config.restore_in_tools,
          });
          if (st !== secretsPanelState) return;
          st.config = saved || st.config;
          setCachedSecretsConfig(st.config);
          st.notice = "Updated pasted secrets protection.";
        } catch (err) {
          st.config = { ...st.config, mode: prev };
          st.error = (err && err.message) || "Could not save secrets setting.";
        } finally {
          st.saving = false;
          st.mounted?.();
        }
      },
    });

    const restoreCheck = el("input", {
      type: "checkbox",
      id: "secrets-restore-tools",
      checked: st.config.restore_in_tools !== false,
      disabled: Boolean(st.saving),
      on: {
        change: async (ev) => {
          const prev = st.config.restore_in_tools;
          const next = Boolean(ev.target.checked);
          st.config = { ...st.config, restore_in_tools: next };
          st.revision++;
          st.saving = true;
          st.error = "";
          st.notice = "";
          st.mounted?.();
          try {
            const saved = await saveSecretsConfig({
              mode: st.config.mode,
              restore_in_tools: next,
            });
            if (st !== secretsPanelState) return;
            st.config = saved || st.config;
            setCachedSecretsConfig(st.config);
            st.notice = "Updated tool restoration preference.";
          } catch (err) {
            st.config = { ...st.config, restore_in_tools: prev };
            st.error = (err && err.message) || "Could not save tool restoration setting.";
          } finally {
            st.saving = false;
            st.mounted?.();
          }
        },
      },
    });

    const clearVaultBtn = el("button", {
      type: "button",
      class: "btn sm",
      id: "secrets-clear-vault-btn",
      disabled: Boolean(st.saving),
      text: "Clear session secret vault (" + Number(st.config.vaulted_count || 0) + ")",
      on: {
        click: async () => {
          st.revision++;
          st.saving = true;
          st.error = "";
          st.notice = "";
          st.mounted?.();
          try {
            await clearSecretsVault();
            if (st !== secretsPanelState) return;
            clearDraftSecrets();
            st.config = { ...st.config, vaulted_count: 0 };
            setCachedSecretsConfig(st.config);
            st.notice = "Cleared in-memory secret vault.";
          } catch (err) {
            st.error = (err && err.message) || "Could not clear secret vault.";
          } finally {
            st.saving = false;
            st.mounted?.();
          }
        },
      },
    });

    content.append(
      el(
        "div",
        { class: "field" },
        el("label", { attrs: { for: "secrets-mode-select" }, text: "Protection mode" }),
        modeSelect,
      ),
      el(
        "label",
        { class: "memory-toggle-row" },
        restoreCheck,
        el(
          "div",
          { class: "memory-toggle-copy" },
          el("span", { class: "memory-toggle-title", text: "Restore hidden secrets in local tools" }),
          el("span", {
            class: "memory-toggle-desc",
            text: "Only Eva’s local command runner can restore a protected value. Review the command first. It can write files or contact other services.",
          }),
        ),
      ),
      el("div", { class: "actions" }, clearVaultBtn),
    );
  };

  // Settings can remount while a save is in flight. Refresh the current
  // panel and never let an earlier read undo a later change or vault clear.
  st.mounted = renderInner;
  renderInner();
  if (!st.loading && !st.saving && typeof fetch === "function") {
    const revision = st.revision;
    st.loading = true;
    fetchSecretsConfig()
      .then((cfg) => {
        if (!cfg || st !== secretsPanelState || revision !== st.revision) return;
        st.config = cfg;
        setCachedSecretsConfig(cfg);
        st.mounted?.();
      })
      .catch(() => {})
      .finally(() => { st.loading = false; });
  }

  return p.el;
}

const SETTINGS_CATEGORIES = [
  { id: "general", label: "General" },
  { id: "models", label: "Models & Agents", short: "Models" },
  { id: "memory", label: "Memory & Best Practices", short: "Memory" },
  { id: "safety", label: "Safety & Sandbox", short: "Safety" },
  { id: "connections", label: "Connections & Phone", short: "Connections" },
  { id: "messaging", label: "Messaging" },
  { id: "maintenance", label: "Maintenance" },
];

export function renderSettings(
  root,
  {
    onSettingsGuide,
    level = "build",
    themeChoice = "system",
    authEnforced = false,
    signedIn = false,
    health = null,
    routeLoading = false,
    routeSaving = false,
    routeError = "",
    routeSavedMessage = "",
    route = null,
    lanesLoading = false,
    lanesError = "",
    lanesData = null,
    lanesUnavailable = false,
    modelOrder = null,
    routePickSaving = "",
    onChangeFirstPick,
    expandedLaneIds = null,
    checks = null,
    updateStatusLoading = false,
    updateStatusData = null,
    updateStatusUnavailable = false,
    onToggleLane,
    onLevelChange,
    onThemeChange,
    onSignOut,
    onChangePolicy,
    onRetryRoute,
    workLevel = null,
    phonePair = null,
    harnessSettings = null,
  },
) {
  let categoryHost = null;
  const messaging = health?.features?.includes("chat_channels") ?
    messagingPanel(root, { preview: health.service === "eva-web-preview", signedIn }) : null;
  if (messaging) messaging.el.classList.remove("is-cat-hidden");
  else {
    clearMessaging();
    if (settingsActiveCategory === "messaging") settingsActiveCategory = "general";
  }
  const applyCategory = (catId) => {
    settingsActiveCategory = catId || "general";
    if (!categoryHost) return;
    for (const btn of categoryHost.querySelectorAll(".settings-cat-btn")) {
      btn.setAttribute("aria-current", btn.dataset.settingsCat === settingsActiveCategory ? "page" : "false");
    }
    for (const sec of categoryHost.querySelectorAll("[data-settings-category]")) {
      const match = sec.dataset.settingsCategory === settingsActiveCategory;
      sec.className = sec.className.replace(/\bis-cat-hidden\b/g, "").trim() + (match ? "" : " is-cat-hidden");
    }
    messaging?.show(settingsActiveCategory === "messaging");
  };

  const tagPanel = (node, catId) => {
    if (!node) return null;
    node.dataset.settingsCategory = catId;
    if (catId !== settingsActiveCategory) {
      node.className = (node.className || "panel") + " is-cat-hidden";
    }
    return node;
  };

  const { nav, filter, browse, close } = buildSettingsMap(
    level,
    [phonePair?.available && "phone_pairing", workLevel?.available && "work_level",
      harnessSettings && !harnessSettings.unavailable && "chat_defaults", messaging && "chat_channels"],
    typeof root.querySelector === "function" ? root.querySelector("#settings-map-filter") : null,
    (anchor) => scrollToSettingsAnchor(anchor, applyCategory),
  );

  const returning = memoryPanelState.panel?.isConnected === false;
  const openPanels = ["settings-freehand", "settings-connected-agents"]
    .filter(id => root.querySelector?.("#" + id)?.open);
  clear(root);

  const catNav = el(
    "nav",
    { class: "settings-cat-nav", attrs: { "aria-label": "Settings categories" } },
    SETTINGS_CATEGORIES.filter(c => c.id !== "messaging" || messaging).map((c) =>
      el("button", {
        type: "button",
        class: "settings-cat-btn",
        id: "settings-cat-" + c.id,
        attrs: {
          "data-settings-cat": c.id,
          "aria-label": c.id === "connections" && !phonePair?.available ? c.short : c.label,
          "aria-current": c.id === settingsActiveCategory ? "page" : "false",
        },
        on: { click: () => {
          if (!nav.hidden) close();
          applyCategory(c.id);
          if (pane.getBoundingClientRect().top < 0) pane.scrollIntoView({ block: "start" });
        } },
      }, c.short && (c.id !== "connections" || phonePair?.available)
        ? [el("span", { class: "settings-full", text: c.label }), el("span", { class: "settings-short", text: c.short })]
        : c.short || c.label),
    ),
  );

  const pane = el(
    "div",
    { class: "settings-cat-pane" },
    tagPanel(buildLevelPanel(level, onLevelChange), "general"),
    tagPanel(buildAppearancePanel(themeChoice, onThemeChange), "general"),
    tagPanel(buildTemplatesPanel(health?.features?.includes("personal_templates")), "general"),
    tagPanel(buildFirstStepsPanel(checks, health?.features?.includes("device_readiness")), "general"),
    tagPanel(buildAboutPanel(health), "general"),
    tagPanel(buildHarnessPanel(harnessSettings, health?.service === "eva-web-preview"), "models"),
    tagPanel(
      buildRoutePanel({
        loading: routeLoading,
        saving: routeSaving,
        pickSaving: routePickSaving,
        error: routeError,
        savedMessage: routeSavedMessage,
        route,
        onChangePolicy,
        onChangeFirstPick,
        onRetry: onRetryRoute,
      }),
      "models",
    ),
    tagPanel(
      buildLanesPanel({
        loading: lanesLoading,
        error: lanesError,
        data: lanesData,
        unavailable: lanesUnavailable,
        expandedLaneIds,
        onToggleLane,
        onRetry: onRetryRoute,
        modelOrder,
      }),
      "models",
    ),
    tagPanel(buildMemoryPanel(returning, health?.features), "memory"),
    tagPanel(workLevel && workLevel.available ? buildWorkLevelPanel(workLevel) : null, "safety"),
    tagPanel(buildSecretsPanel(), "safety"),
    tagPanel(buildConnectionPanel({ authEnforced, signedIn, onSignOut }), "connections"),
    tagPanel(phonePair && phonePair.available ? buildPhonePanel(phonePair) : null, "connections"),
    tagPanel(messaging?.el, "messaging"),
    tagPanel(
      buildMaintenancePanel({
        loading: updateStatusLoading,
        data: updateStatusData,
        unavailable: updateStatusUnavailable,
        health,
      }),
      "maintenance",
    ),
  );

  const shell = el("div", { class: "settings-shell" }, catNav, pane);
  categoryHost = shell;

  const page = el(
    "div",
    { class: "view settings-view" },
    el(
      "div",
      { class: "page-head" },
      el(
        "div",
        { class: "page-head-main" },
        el("h1", { class: "title", text: "Settings", tabindex: -1 }),
      ),
      settingsGuideButton(onSettingsGuide),
      el("div", { class: "settings-find" }, filter, browse),
    ),
    nav,
    shell,
  );

  for (const id of openPanels) {
    const node = pane.querySelector("#" + id);
    if (node) node.open = true;
  }
  root.append(page);
  messaging?.show(settingsActiveCategory === "messaging");
}
