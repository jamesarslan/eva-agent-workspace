// Templates are drafts. Only the explicit preview action calls the local renderer.
import { el } from "./dom.js";
import { empty, notice, skeleton } from "./components.js";
import { isLevelVisible, normalizeLevel } from "./router.js";
import { guardSavedText } from "./secrets.js";
import { editTemplate } from "./template-editor.js";
import { resumeHere, setOpener } from "./drafts.js";

const SECTIONS = [
  { key: "chat", label: "Chat", title: "Chat starters", level: "chat" },
  { key: "work", label: "Work", title: "Work recipes", level: "work" },
  { key: "factory", label: "Build", title: "Factory jobs", level: "work" },
];

const MULTILINE = new Set([
  "notes", "text", "tasks", "report", "expected", "evidence", "symptom", "feature",
  "examples", "first", "second", "targets", "desktop", "phone",
  "changes", "alert", "tickets", "note", "checks",
]);

function sectionFor(item) {
  return SECTIONS.find((s) => s.key === item.kind) || SECTIONS[0];
}

function visibleAt(item, level) {
  // All options includes Factory jobs, even those marked Build.
  const minimum = item.kind === "factory" ? "work" : item.level || sectionFor(item).level;
  return isLevelVisible(normalizeLevel(minimum), level);
}

function button(text, click, props) {
  return el("button", { type: "button", class: "btn", text, on: { click }, ...props });
}

function setupNotice(detail, preview, inComposer) {
  const status = preview?.needs_status ? preview : detail;
  const needs = detail.needs || {};
  const missing = (status.missing_needs?.length ? status.missing_needs : status.needs_status?.filter((n) => !n.met)) || [];
  if (status.ready !== false && !missing.length) return null;
  const links = [];
  function link(kind, required, title, route) {
    if (missing.some((n) => n.kind) ? missing.some((n) => n.kind === kind) : required) {
      links.push(el("a", { href: "#/" + route, text: title }));
    }
  }
  link("pack", needs.packs?.length, "Packs", "packs");
  link("plugin", needs.plugins?.length, "Plugins", "plugins");
  link("tool_model", needs.tool_model, "Models", "models");
  link("factory", needs.factory, "Factories", "factories");
  if (!needs.factory) link("code_folder", needs.code_folder, "This computer", "computer");
  const labels = missing.map((n) => n.label || n.name || n.kind || String(n));
  return el("div", { id: "template-missing-needs", class: "template-needs", attrs: { role: "status" } },
    el("span", { text: labels.length ? "To run this, set up " + labels.join(" and ") + "." : "Setup needed before running." }),
    inComposer ? null : links,
  );
}

function previewBox(props, preview) {
  const { detail, copied, chatBlock, onSendToChat, onCopyPrompt, onDraftRun, onOpenInFactories } = props;
  const text = preview.rendered;
  const factory = detail.kind === "factory";
  const canDraft = factory && typeof onDraftRun === "function";
  const prompt = el("pre", { id: "template-rendered-text", text, tabIndex: 0 });
  const expand = button("Show all", () => {
    const full = prompt.classList.toggle("is-expanded");
    expand.setAttribute("aria-expanded", String(full));
    expand.textContent = full ? "Show less" : "Show all";
  }, {
    id: "template-expand", class: "btn sm quiet", hidden: true,
    attrs: { "aria-controls": prompt.id, "aria-expanded": "false" },
  });
  return el("section", { class: "template-preview", id: "template-rendered-box", attrs: { "aria-label": "Prompt preview" } },
    el("div", { class: "template-actions" }, el("h2", { text: "Prompt preview" }), expand),
    prompt,
    chatBlock ? el("p", { class: "hint", text: chatBlock }) : null,
    props.onInsert ? button(props.insertLabel, () => props.onInsert(text), {
      class: "btn primary", id: "template-insert",
    }) : el("div", { class: "template-actions" },
      canDraft ? button("Review in Runs", () => onDraftRun(text), {
        class: "btn primary", id: "template-open-factories-btn",
      }) : null,
      chatBlock
        ? el("a", { class: "btn", id: "template-back-chat", text: "Back to Chat", href: "#/chat" })
        : button("Draft in Chat", () => onSendToChat?.(text), {
            class: canDraft ? "btn" : "btn primary", id: "template-send-chat-btn",
          }),
      button(copied ? "Copied" : "Copy prompt", () => onCopyPrompt?.(text), { id: "template-copy-btn" }),
      factory && !canDraft ? button("Open in Factories", () => onOpenInFactories?.(preview), {
        id: "template-open-factories-btn",
      }) : null,
    ),
  );
}

function buildDetail(props) {
  const { selectedId, detail, detailError, inputValues, rendering, renderError, rendered } = props;
  const box = el("section", {
    id: "template-detail-panel", class: "template-detail", attrs: { "aria-labelledby": "template-detail-title" },
  });
  const toolbar = el("div", { class: "template-tools" },
    button("Back to templates", () => props.onCloseDetail?.(), { id: "template-detail-close", class: "template-back" }),
  );
  if (props.onTemplateChange && detail?.revision) {
    const open = (duplicate, draft = null) => editTemplate({ detail, duplicate, onChange: props.onTemplateChange, draft });
    setOpener("template", draft => open(draft.data.duplicate, draft), { owner: box });
    toolbar.append(button("Duplicate", () => open(true), { class: "btn sm quiet", id: "template-duplicate" }));
    if (detail.editable) toolbar.append(button("Edit", () => open(false), { class: "btn sm", id: "template-edit" }));
  }
  box.append(
    toolbar,
    el("h1", {
      id: "template-detail-title", class: "title", tabIndex: -1,
      text: detail ? detail.title || selectedId : detailError ? "Template unavailable" : "Loading template",
    }),
  );
  if (!detail) {
    box.append(detailError ? notice("danger", detailError, {
      actions: [button("Try again", () => props.onRetryDetail?.(selectedId))],
    }) : skeleton(3, "template details"));
    return box;
  }
  const preview = rendered?.id === detail.id && typeof rendered.rendered === "string" ? rendered : null;
  const setup = setupNotice(detail, preview, props.onInsert);
  if (detail.summary && detail.summary !== detail.title) box.append(el("p", { class: "template-summary", text: detail.summary }));
  if (props.onTemplateChange && detail.source === "user" && !detail.editable) {
    box.append(el("p", { class: "hint", text: "Managed in a file. Duplicate it to make an editable copy." }));
  }
  if (setup) box.append(setup);

  const form = el("form", { id: "template-render-form", class: "template-form" });
  for (const input of detail.inputs || []) {
    const name = input.name;
    const id = "template-input-" + name.replace(/[^a-zA-Z0-9_-]/g, "_");
    const multiline = MULTILINE.has(name) || detail.source === "user";
    const field = el(multiline ? "textarea" : "input", {
      id, type: multiline ? undefined : "text", rows: multiline ? (MULTILINE.has(name) ? 3 : 2) : undefined,
      value: Object.hasOwn(inputValues || {}, name) ? inputValues[name] : input.default ?? "",
      placeholder: input.default ?? "", required: input.required,
      attrs: { "data-template-input": name },
    });
    // Keep named controls for form readers without masking submit(), append()
    // or other methods when a personal question happens to share a name.
    if (!(name in form)) field.name = name;
    field.addEventListener("input", () => {
      field.setCustomValidity("");
      // Remove only the stale result. Keep focus and the insertion point.
      box.querySelector("#template-rendered-box")?.remove();
      form.querySelector('.notice[role="alert"]')?.remove();
      form.querySelector("#template-render-btn").hidden = false;
      props.onInputChange?.(name, field.value);
    });
    form.append(el("div", { class: "template-field" },
      el("label", { class: "field-label", htmlFor: id }, input.question || name,
        input.required ? null : el("span", { text: "Optional" })),
      field,
    ));
  }
  const guard = guardSavedText(...form.querySelectorAll("[data-template-input]"));
  form.append(guard.warning);
  if (renderError) form.append(notice("danger", renderError));
  form.append(
    el("div", { class: "template-actions" },
      el("button", {
        type: "submit", class: "btn primary", id: "template-render-btn", hidden: !!preview,
        disabled: rendering, text: rendering ? "Preparing…" : "Preview prompt",
      }),
      el("span", { class: "hint", text: "Preview only. You choose when to send or run." }),
    ),
  );
  form.addEventListener("submit", (event) => {
    event.preventDefault();
    if (!guard.valid()) return;
    for (const field of form.querySelectorAll("[required]")) {
      if (!field.value.trim()) {
        field.setCustomValidity("Fill in this field.");
        field.reportValidity();
        return;
      }
    }
    if (!rendering && !form.querySelector("#template-render-btn").hidden) props.onSubmitRender?.(detail.id);
  });
  box.append(form);
  if (preview) box.append(previewBox(props, preview));
  return box;
}

function buildRow(item, showSetup, select) {
  return el("button", {
    type: "button", class: "template-card",
    attrs: { "data-template-id": item.id, "data-template-kind": item.kind, "data-source": item.source },
    on: { click: () => select?.(item.id) },
  },
    el("span", { class: "template-card-title" }, item.title || item.id,
      item.source === "user" ? el("span", { class: "template-personal", text: "Personal" }) : null),
    item.summary && item.summary !== item.title ? el("span", { class: "template-card-summary", text: item.summary }) : null,
    showSetup && item.ready === false ? el("span", { class: "template-setup", text: "Needs setup" }) : null,
  );
}

function buildCatalog(props, previous) {
  const level = normalizeLevel(props.uiLevel);
  const items = props.data?.templates || [];
  const visible = items.filter((item) => visibleAt(item, level))
    .sort((a, b) => Number(b.source === "user") - Number(a.source === "user"));
  const groups = SECTIONS.filter((group) => isLevelVisible(group.level, level));
  const tab = groups.some((group) => group.key === props.activeTab) ? props.activeTab : "all";
  const catalog = el("div", { id: "template-catalog", hidden: !!props.selectedId });
  if (props.onTemplateChange) {
    setOpener("template-new", draft => editTemplate({ level, onChange: props.onTemplateChange, draft }), { owner: catalog });
  }
  const head = el("div", { class: "page-head templates-head" },
    props.onInsert ? null : el("h1", { class: "title", text: "Templates", tabIndex: -1 }),
    props.onTemplateChange ? button("New template", () => editTemplate({ level, onChange: props.onTemplateChange }), {
      id: "template-new", class: "btn sm primary", attrs: { "aria-haspopup": "dialog" },
    }) : null,
  );
  catalog.append(head);
  if (!props.data && props.loading) {
    catalog.append(skeleton(4, "templates"));
    return catalog;
  }
  if (props.error) {
    catalog.append(notice(props.data ? "warn" : "danger", props.error, {
      actions: [button("Try again", () => props.onRetry?.())],
    }));
    if (!props.data) return catalog;
  }

  const search = el("input", {
    type: "search", id: "templates-search", placeholder: "Find a template", autocomplete: "off",
    value: previous?.querySelector("#templates-search")?.value ?? props.initialSearch ?? "",
    attrs: { "aria-label": "Search templates" },
  });
  const filter = el("select", { id: "templates-filter", attrs: { "aria-label": "Filter templates" } },
    el("option", { value: "all", text: "All" }),
    el("option", { value: "personal", text: "Personal" }),
    el("option", { value: "ready", text: "Ready" }),
    el("option", { value: "setup", text: "Needs setup" }),
  );
  filter.value = previous?.querySelector("#templates-filter")?.value || "all";
  const live = el("span", { class: "sr-only", attrs: { role: "status" } });
  const list = el("div", { class: "template-list" });
  const tabs = el("div", { class: "tab-bar templates-tabs", attrs: { role: "group", "aria-label": "Template categories" } });
  if (groups.length > 1) {
    for (const { key, label, title } of [{ key: "all", label: "All", title: "All templates" }, ...groups]) {
      tabs.append(el("button", {
        class: "tab-btn", type: "button", title,
        attrs: { "data-templates-tab": key, "aria-pressed": key === tab },
        on: { click: () => props.onSelectTab?.(key) },
      }, label, el("span", { class: "templates-tab-count" })));
    }
    tabs.addEventListener("keydown", (event) => {
      if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
      event.preventDefault();
      const current = event.target;
      const next = event.key === "ArrowRight"
        ? current.nextElementSibling || tabs.firstElementChild
        : current.previousElementSibling || tabs.lastElementChild;
      next.click();
    });
    head.append(tabs);
  }
  catalog.append(el("div", { class: "templates-filters" }, search, filter), live, list);

  function reset() {
    search.value = "";
    filter.value = "all";
    if (tab !== "all") props.onSelectTab?.("all");
    else update();
    search.focus();
  }
  function update() {
    const words = search.value.toLowerCase().trim().split(/\s+/).filter(Boolean);
    list.classList.toggle("has-search", !!words.length);
    const hits = visible.filter((item) => {
      if (filter.value === "personal" ? item.source !== "user"
        : filter.value !== "all" && (item.ready === false ? "setup" : "ready") !== filter.value) return false;
      const terms = [item.id, item.title, item.summary, sectionFor(item).title, ...(item.needs_status || []).map((n) => n.label)];
      const text = terms.join(" ").toLowerCase();
      return words.every((word) => text.includes(word));
    });
    const results = document.createDocumentFragment();
    let count = 0;
    for (const group of groups) {
      const rows = hits.filter((item) => sectionFor(item) === group);
      const counter = tabs.querySelector('[data-templates-tab="' + group.key + '"] span');
      if (counter) counter.textContent = rows.length;
      if (!rows.length || (tab !== "all" && group.key !== tab)) continue;
      count += rows.length;
      const allNeedSetup = rows.every((item) => item.ready === false);
      results.append(el("section", { class: "templates-section", attrs: { "data-templates-section": group.key } },
        el("h2", { class: "templates-section-title" }, group.title,
          groups.length === 1 ? el("span", { class: "templates-tab-count", text: rows.length }) : null,
          allNeedSetup ? el("span", { class: "template-setup", text: "Needs setup" }) : null),
        rows.map((item) => buildRow(item, !allNeedSetup, props.onSelectTemplate)),
      ));
    }
    if (tabs.firstChild) tabs.firstChild.lastChild.textContent = hits.length;
    live.textContent = count + (count === 1 ? " template" : " templates");
    const noPersonal = filter.value === "personal" && !visible.some((t) => t.source === "user");
    if (!count) results.append(empty(noPersonal ? "No personal templates here yet" : visible.length ? "No matching templates" : "No templates available", {
      detail: noPersonal ? "Create one in Settings → Templates." : "",
      actions: visible.length ? [button("Clear filters", reset, { id: "templates-clear" })] : [],
    }));
    list.replaceChildren(results);
  }
  search.addEventListener("input", update);
  filter.addEventListener("change", update);
  search.addEventListener("keydown", (event) => {
    if (event.isComposing) return;
    if (event.key === "ArrowDown" || event.key === "Enter" && props.onInsert) {
      event.preventDefault();
      const first = list.querySelector(".template-card");
      if (event.key === "Enter") first?.click();
      else first?.focus();
    } else if (event.key === "Escape") {
      if (props.onInsert && !search.value && filter.value === "all" && tab === "all") return;
      event.preventDefault();
      reset();
    } else if (event.key === "Enter" && list.querySelectorAll(".template-card").length === 1) {
      list.querySelector(".template-card").click();
    }
  });
  list.addEventListener("keydown", (event) => {
    if (event.key !== "ArrowUp" && event.key !== "ArrowDown") return;
    event.preventDefault();
    const rows = [...list.querySelectorAll(".template-card")];
    const index = rows.indexOf(event.target) + (event.key === "ArrowUp" ? -1 : 1);
    (rows[index] || search).focus();
  });
  update();

  const hidden = items.length - visible.length;
  if (hidden) {
    head.append(el("div", { id: "templates-show-more-note", class: "templates-more-note" },
      el("span", { text: hidden + (hidden === 1 ? " more template" : " more templates") }),
      props.onOpenShowMore ? button("Show all",
        (event) => props.onOpenShowMore(event.currentTarget), {
        id: "templates-show-more-btn", class: "btn sm", attrs: { "aria-haspopup": "dialog" },
      }) : null,
    ));
  }
  return catalog;
}

export function renderTemplates(root, props) {
  const previous = root.querySelector(".templates-view");
  const active = previous?.contains(document.activeElement) ? document.activeElement : null;
  const opened = previous?.dataset.opened || previous?.dataset.returnTo;
  const page = el("div", {
    class: "view templates-view", attrs: { "data-loaded": !!props.data, "data-opened": props.selectedId || "" },
  });
  if (props.selectedId) page.append(buildDetail(props));
  page.append(buildCatalog(props, previous));
  root.replaceChildren(page);
  // The template a draft belongs to can load after the page.
  if (props.onTemplateChange && props.detail) resumeHere("template");
  const prompt = page.querySelector("#template-rendered-text");
  if (prompt && prompt.scrollHeight > prompt.clientHeight + 1) {
    const expand = page.querySelector("#template-expand");
    expand.hidden = false;
    const prior = previous?.querySelector("#template-rendered-text");
    if (prior?.classList.contains("is-expanded")) expand.click();
    else if (prior) prompt.scrollTop = prior.scrollTop;
  }

  // The host repaints on both navigation and asynchronous list/detail refreshes.
  let target;
  if (props.selectedId) {
    if (prompt && !previous?.querySelector("#template-rendered-text")) {
      target = prompt;
    } else if (props.renderError && !previous?.querySelector('.notice[role="alert"]')) {
      target = page.querySelector('.notice[role="alert"]');
      if (target) target.tabIndex = -1;
    } else if (props.detail && !previous?.querySelector("#template-render-form")) {
      target = page.querySelector("#template-detail-title");
    }
  } else if (opened || active?.dataset.templateId) {
    if (opened) page.dataset.returnTo = opened;
    target = Array.from(page.querySelectorAll(".template-card")).find((row) =>
      row.dataset.templateId === (opened || active.dataset.templateId));
    if (!target) delete page.dataset.returnTo;
  } else if (active?.dataset.templatesTab || active?.id === "templates-clear") {
    target = page.querySelector(active.id === "templates-clear" ? "#templates-search" : '[aria-pressed="true"]');
  }
  if (!target && active?.id) target = page.querySelector("#" + CSS.escape(active.id));
  if (!target || target.closest("[hidden]")) return;
  target.focus({ preventScroll: true });
  if (target.setSelectionRange && active?.id === target.id) target.setSelectionRange(active.selectionStart, active.selectionEnd);
  requestAnimationFrame(() => {
    if (!target.isConnected) return;
    if (page.dataset.returnTo) {
      delete page.dataset.returnTo;
      if (document.activeElement.matches("body, h1")) target.focus({ preventScroll: true });
    }
    if (target === document.activeElement) (target.closest("#template-rendered-box") || target).scrollIntoView({ block: "nearest" });
  });
}
