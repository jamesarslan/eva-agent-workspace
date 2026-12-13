// Templates gallery view: Chat starters, Work recipes, and Factory jobs.

import { clear, el } from "./dom.js";
import { chip, empty, notice, skeleton } from "./components.js";
import { isLevelVisible, LEVEL_META, nextLevelFor, normalizeLevel } from "./router.js";

const SECTIONS = [
  {
    key: "chat",
    title: "Chat starters",
    badge: "Chat starter",
    minLevel: "chat",
    description: "Ready-to-use prompts you can fill in and send straight to Chat.",
  },
  {
    key: "work",
    title: "Work recipes",
    badge: "Work recipe",
    minLevel: "work",
    description: "Repeatable tasks that use your packs, plugins, and tools.",
  },
  {
    key: "factory",
    title: "Factory jobs",
    badge: "Factory job",
    minLevel: "work",
    description: "Structured code jobs built for a guarded or autonomous factory.",
  },
];

function kindMeta(kind) {
  const k = String(kind || "chat").toLowerCase();
  return SECTIONS.find((s) => s.key === k) || SECTIONS[0];
}

function templateLevel(tpl) {
  // The Build level describes the job. The All tools view includes factory jobs.
  if (tpl && tpl.kind === "factory") return kindMeta(tpl.kind).minLevel;
  if (tpl && tpl.level) return normalizeLevel(tpl.level);
  const k = String((tpl && tpl.kind) || "chat").toLowerCase();
  if (k === "chat") return "chat";
  return "work";
}

const MULTILINE_FIELDS = new Set(["notes", "text", "tasks", "report", "expected", "evidence", "symptom", "feature"]);

function formatMissingNeedPlain(item) {
  if (!item) return "";
  if (typeof item === "string") return item;
  const label = item.label || item.name || item.kind || "Setup item";
  const reason = item.reason || item.detail || "";
  if (reason && !String(label).includes(reason)) {
    return label + " — " + reason;
  }
  return String(label);
}

function collectMissingNeeds(tpl) {
  if (!tpl) return [];
  if (Array.isArray(tpl.missing_needs) && tpl.missing_needs.length > 0) {
    return tpl.missing_needs.map(formatMissingNeedPlain).filter(Boolean);
  }
  if (Array.isArray(tpl.needs_status)) {
    const missing = tpl.needs_status
      .filter((n) => n && n.met === false)
      .map(formatMissingNeedPlain)
      .filter(Boolean);
    if (missing.length > 0) return missing;
  }
  const needs = tpl.needs || {};
  const fallback = [];
  if (Array.isArray(needs.packs)) {
    for (const p of needs.packs) fallback.push("Pack: " + p);
  }
  if (Array.isArray(needs.plugins)) {
    for (const p of needs.plugins) fallback.push("Plugin: " + p);
  }
  if (needs.code_folder) fallback.push("Code folder");
  if (needs.factory) fallback.push("Code factory");
  if (needs.tool_model) fallback.push("Tool-capable model");
  return tpl.ready === false ? fallback : [];
}

function readinessLabel(tpl) {
  if (tpl && tpl.ready !== false) return { text: "Ready", kind: "ok" };
  const missing = collectMissingNeeds(tpl);
  if (missing.length === 0) return { text: "Needs setup", kind: "warn" };
  const first = missing[0];
  const suffix = missing.length > 1 ? " +" + (missing.length - 1) : "";
  return { text: "Needs: " + first + suffix, kind: "warn" };
}

function guidanceLinksForNeeds(tpl) {
  const links = [];
  const needs = (tpl && tpl.needs) || {};
  if (Array.isArray(needs.packs) && needs.packs.length > 0) {
    links.push({ label: "Open Packs", href: "#/packs" });
  }
  if (Array.isArray(needs.plugins) && needs.plugins.length > 0) {
    links.push({ label: "Open Plugins", href: "#/plugins" });
  }
  if (needs.factory) {
    links.push({ label: "Open Factories", href: "#/factories" });
  }
  if (needs.tool_model) {
    links.push({ label: "Open Models", href: "#/models" });
  }
  if (needs.code_folder && !needs.factory) {
    links.push({ label: "Open This computer", href: "#/computer" });
  }
  return links;
}

function buildTemplateCard(tpl, { selected, onSelect }) {
  const meta = kindMeta(tpl.kind);
  const readyInfo = readinessLabel(tpl);
  const card = el(
    "button",
    {
      class: "template-card" + (selected ? " selected" : ""),
      type: "button",
      attrs: {
        "data-template-id": tpl.id || "",
        "data-template-kind": meta.key,
        "aria-pressed": selected ? "true" : "false",
      },
      on: {
        click: () => onSelect && onSelect(tpl.id),
      },
    },
    el(
      "div",
      { class: "template-card-head" },
      el("h3", { class: "template-card-title", text: tpl.title || tpl.id || "Template" }),
    ),
    tpl.summary ? el("p", { class: "template-card-summary", text: tpl.summary }) : null,
    el(
      "div",
      { class: "template-card-badges" },
      chip(meta.badge, "accent"),
      chip(readyInfo.text, readyInfo.kind),
    ),
  );
  return card;
}

function buildDetailPanel({
  selectedId,
  detailLoading,
  detailError,
  detail,
  inputValues,
  rendering,
  renderError,
  rendered,
  copied,
  onClose,
  onRetryDetail,
  onInputChange,
  onSubmitRender,
  onSendToChat,
  onCopyPrompt,
  onOpenInFactories,
  onDraftRun,
}) {
  if (!selectedId) return null;

  const box = el("section", {
    class: "template-detail",
    id: "template-detail-panel",
    attrs: { "aria-labelledby": "template-detail-title" },
  });

  if (detailLoading && !detail) {
    box.append(
      el(
        "div",
        { class: "template-detail-head" },
        el("h2", { class: "template-detail-title", id: "template-detail-title", text: "Loading template" }),
        el("button", {
          class: "btn sm quiet",
          type: "button",
          id: "template-detail-close",
          text: "Close",
          on: { click: () => onClose && onClose() },
        }),
      ),
      skeleton(3, "template details"),
    );
    return box;
  }

  if (detailError && !detail) {
    box.append(
      el(
        "div",
        { class: "template-detail-head" },
        el("h2", { class: "template-detail-title", id: "template-detail-title", text: "Template details" }),
        el("button", {
          class: "btn sm quiet",
          type: "button",
          id: "template-detail-close",
          text: "Close",
          on: { click: () => onClose && onClose() },
        }),
      ),
      notice("danger", detailError, {
        actions: [
          el("button", {
            class: "btn sm",
            type: "button",
            text: "Try again",
            on: { click: () => onRetryDetail && onRetryDetail(selectedId) },
          }),
        ],
      }),
    );
    return box;
  }

  if (!detail) return null;

  const meta = kindMeta(detail.kind);
  const readyInfo = readinessLabel(detail);
  const missingNeeds = collectMissingNeeds(detail);
  const guidanceLinks = guidanceLinksForNeeds(detail);
  const inputs = Array.isArray(detail.inputs) ? detail.inputs : [];
  const values = inputValues || {};

  box.append(
    el(
      "div",
      { class: "template-detail-head" },
      el(
        "div",
        { class: "template-detail-title-group" },
        el("h2", {
          class: "template-detail-title",
          id: "template-detail-title",
          text: detail.title || detail.id || "Template",
        }),
        detail.summary ? el("p", { class: "template-detail-summary", text: detail.summary }) : null,
        el(
          "div",
          { class: "template-card-badges" },
          chip(meta.badge, "accent"),
          chip(readyInfo.text, readyInfo.kind),
        ),
      ),
      el("button", {
        class: "btn sm quiet",
        type: "button",
        id: "template-detail-close",
        text: "Close",
        on: { click: () => onClose && onClose() },
      }),
    ),
  );

  if (detail.ready === false || missingNeeds.length > 0) {
    const needsBox = el(
      "div",
      { class: "template-needs-box", id: "template-missing-needs", attrs: { role: "status" } },
      el("p", {
        class: "template-needs-title",
        text: "Set up these items before running this template:",
      }),
      el(
        "ul",
        { class: "template-needs-list" },
        (missingNeeds.length > 0 ? missingNeeds : ["Additional setup is needed on this computer."]).map((item) =>
          el("li", { text: item }),
        ),
      ),
    );
    if (guidanceLinks.length > 0) {
      needsBox.append(
        el(
          "div",
          { class: "template-needs-links" },
          guidanceLinks.map((lnk) =>
            el("a", { class: "btn sm", href: lnk.href, text: lnk.label }),
          ),
        ),
      );
    }
    box.append(needsBox);
  }

  const form = el("form", {
    class: "template-form",
    id: "template-render-form",
    attrs: { novalidate: "" },
    on: {
      submit: (ev) => {
        ev.preventDefault();
        if (onSubmitRender) onSubmitRender(detail.id);
      },
    },
  });

  if (inputs.length > 0) {
    for (const input of inputs) {
      const name = String(input.name || "");
      const inputId = "template-input-" + name.replace(/[^a-zA-Z0-9_-]/g, "_");
      const currentVal =
        values[name] !== undefined
          ? String(values[name])
          : input.default !== undefined && input.default !== null
            ? String(input.default)
            : "";
      const label = el(
        "label",
        { class: "template-field-label", attrs: { for: inputId } },
        input.question || name,
        input.required ? el("span", { class: "template-field-req", text: "(required)" }) : null,
      );
      const multiline = MULTILINE_FIELDS.has(name);
      const fieldInput = el(multiline ? "textarea" : "input", {
        id: inputId,
        name,
        type: multiline ? undefined : "text",
        rows: multiline ? 4 : undefined,
        value: currentVal,
        placeholder: input.default ? String(input.default) : "",
        attrs: {
          "data-template-input": name,
          required: input.required ? "" : null,
        },
        on: {
          input: (ev) => {
            // Invalidate the preview without rebuilding the form and losing the caret.
            box.querySelector("#template-rendered-box")?.remove();
            form.querySelector('[role="alert"]')?.remove();
            if (onInputChange) onInputChange(name, ev.target.value);
          },
        },
      });
      form.append(el("div", { class: "template-field" }, label, fieldInput));
    }
  } else {
    form.append(
      el("p", {
        class: "templates-section-desc",
        text: "This template has no inputs to fill in. Preview the prompt below.",
      }),
    );
  }

  if (renderError) {
    form.append(notice("danger", renderError));
  }

  form.append(
    el(
      "div",
      { class: "template-actions" },
      el("button", {
        class: "btn primary",
        type: "submit",
        id: "template-render-btn",
        disabled: Boolean(rendering),
        text: rendering ? "Rendering…" : "Preview prompt",
      }),
    ),
  );

  box.append(form);

  if (rendered && rendered.id === detail.id && typeof rendered.rendered === "string") {
    const actionButtons = [
      el("button", {
        class: "btn primary",
        type: "button",
        id: "template-send-chat-btn",
        text: "Send to Chat",
        on: { click: () => onSendToChat && onSendToChat(rendered.rendered) },
      }),
      el("button", {
        class: "btn",
        type: "button",
        id: "template-copy-btn",
        text: copied ? "Copied" : "Copy prompt",
        on: { click: () => onCopyPrompt && onCopyPrompt(rendered.rendered) },
      }),
    ];
    if (meta.key === "factory") {
      const canDraft = typeof onDraftRun === "function";
      actionButtons.push(
        el("button", {
          class: "btn",
          type: "button",
          id: "template-open-factories-btn",
          text: canDraft ? "Review in Runs" : "Open in Factories",
          on: {
            click: () => {
              if (canDraft) onDraftRun(rendered.rendered);
              else if (onOpenInFactories) onOpenInFactories(rendered);
            },
          },
        }),
      );
    }

    box.append(
      el(
        "div",
        { class: "template-rendered-box", id: "template-rendered-box" },
        el("p", { class: "template-rendered-label", text: "Rendered prompt" }),
        el("pre", {
          class: "template-rendered-text",
          id: "template-rendered-text",
          text: rendered.rendered,
        }),
        el("div", { class: "template-actions" }, actionButtons),
      ),
    );
  }

  return box;
}

export function renderTemplates(
  root,
  {
    uiLevel = "chat",
    loading = false,
    error = "",
    data = null,
    activeTab = "all",
    selectedId = "",
    detailLoading = false,
    detailError = "",
    detail = null,
    inputValues = {},
    rendering = false,
    renderError = "",
    rendered = null,
    copied = false,
    onSelectTab,
    onSelectTemplate,
    onCloseDetail,
    onRetry,
    onRetryDetail,
    onInputChange,
    onSubmitRender,
    onSendToChat,
    onCopyPrompt,
    onOpenInFactories,
    onDraftRun,
    onOpenShowMore,
  },
) {
  clear(root);
  const currentLevel = normalizeLevel(uiLevel);
  const allTemplates = Array.isArray(data && data.templates) ? data.templates : [];

  const visibleTemplates = allTemplates.filter((tpl) =>
    isLevelVisible(templateLevel(tpl), currentLevel),
  );
  const hiddenCount = allTemplates.length - visibleTemplates.length;

  const page = el(
    "div",
    { class: "view templates-view", attrs: { "data-loaded": data ? "true" : "false" } },
    el(
      "div",
      { class: "page-head templates-head" },
      el(
        "div",
        { class: "page-head-main templates-head-copy" },
        el("h1", { class: "title", text: "Templates", tabindex: -1 }),
        el("p", {
          class: "lede",
          text: "Choose a template, fill in the details and review the prompt before using it.",
        }),
      ),
    ),
  );

  if (loading && !data) {
    page.append(skeleton(4, "templates"));
    root.append(page);
    return;
  }

  if (error && !data) {
    page.append(
      notice("danger", error, {
        actions: [
          el("button", {
            class: "btn sm",
            type: "button",
            text: "Try again",
            on: { click: () => onRetry && onRetry() },
          }),
        ],
      }),
    );
    root.append(page);
    return;
  }

  if (error) {
    page.append(notice("warn", error));
  }

  const visibleSections = SECTIONS.filter((sec) => isLevelVisible(sec.minLevel, currentLevel));
  const countsByKind = new Map();
  for (const sec of SECTIONS) countsByKind.set(sec.key, 0);
  for (const tpl of visibleTemplates) {
    const key = kindMeta(tpl.kind).key;
    countsByKind.set(key, (countsByKind.get(key) || 0) + 1);
  }

  const effectiveTab =
    activeTab === "all" || visibleSections.some((s) => s.key === activeTab) ? activeTab : "all";

  if (visibleSections.length > 1) {
    const tabBar = el("div", {
      class: "templates-tabs",
      attrs: { role: "group", "aria-label": "Template categories" },
    });
    const tabs = [
      { key: "all", label: "All", count: visibleTemplates.length },
      ...visibleSections.map((sec) => ({
        key: sec.key,
        label: sec.title,
        count: countsByKind.get(sec.key) || 0,
      })),
    ];
    for (const t of tabs) {
      tabBar.append(
        el(
          "button",
          {
            class: "templates-tab",
            type: "button",
            attrs: {
              "data-templates-tab": t.key,
              "aria-pressed": effectiveTab === t.key ? "true" : "false",
            },
            on: { click: () => onSelectTab && onSelectTab(t.key) },
          },
          el("span", { text: t.label }),
          el("span", { class: "templates-tab-count", text: String(t.count) }),
        ),
      );
    }
    page.append(tabBar);
  }

  const detailNode = buildDetailPanel({
    selectedId,
    detailLoading,
    detailError,
    detail,
    inputValues,
    rendering,
    renderError,
    rendered,
    copied,
    onClose: onCloseDetail,
    onRetryDetail,
    onInputChange,
    onSubmitRender,
    onSendToChat,
    onCopyPrompt,
    onOpenInFactories,
    onDraftRun,
  });
  if (detailNode) {
    page.append(detailNode);
  }

  if (visibleTemplates.length === 0) {
    page.append(
      empty("No templates available at this level yet.", {
        detail: "Try refreshing or showing more sections to see Work recipes and Factory jobs.",
      }),
    );
  } else {
    const sectionsToRender =
      effectiveTab === "all"
        ? visibleSections
        : visibleSections.filter((s) => s.key === effectiveTab);

    for (const sec of sectionsToRender) {
      const items = visibleTemplates.filter((tpl) => kindMeta(tpl.kind).key === sec.key);
      if (items.length === 0 && effectiveTab === "all") continue;

      const sectionEl = el(
        "section",
        {
          class: "templates-section",
          attrs: { "data-templates-section": sec.key },
        },
        el(
          "div",
          { class: "templates-section-head" },
          el("h2", { class: "templates-section-title", text: sec.title }),
          el("p", { class: "templates-section-desc", text: sec.description }),
        ),
      );

      if (items.length === 0) {
        sectionEl.append(empty("No " + sec.title.toLowerCase() + " yet."));
      } else {
        sectionEl.append(
          el(
            "div",
            { class: "templates-grid" },
            items.map((tpl) =>
              buildTemplateCard(tpl, {
                selected: selectedId === tpl.id,
                onSelect: onSelectTemplate,
              }),
            ),
          ),
        );
      }

      page.append(sectionEl);
    }
  }

  if (hiddenCount > 0) {
    const nextLvl = nextLevelFor(currentLevel);
    const nextLabel = nextLvl && LEVEL_META[nextLvl] ? LEVEL_META[nextLvl].label : "Work";
    const plural = hiddenCount === 1 ? "template is" : "templates are";
    page.append(
      el(
        "div",
        { class: "templates-more-note", id: "templates-show-more-note" },
        el("p", {
          class: "templates-more-note-text",
          text:
            hiddenCount +
            " more " +
            plural +
            " available in " +
            nextLabel +
            " (Work recipes and Factory jobs).",
        }),
        onOpenShowMore
          ? el("button", {
              class: "btn sm",
              type: "button",
              id: "templates-show-more-btn",
              text: "Show more",
              on: { click: (ev) => onOpenShowMore(ev.currentTarget) },
            })
          : null,
      ),
    );
  }

  root.append(page);
}
