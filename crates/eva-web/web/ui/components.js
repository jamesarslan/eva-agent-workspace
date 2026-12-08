// Shared UI component builders returning plain DOM nodes.

import { $, announce, el } from "./dom.js";

const MARKS = new Set(["ok", "idle", "warn", "down", "busy"]);

export function icon(name, { large = false } = {}) {
  const tpl = $("icon-tpl");
  const svg = tpl.content.firstElementChild.cloneNode(true);
  if (large) svg.classList.add("lg");
  svg.querySelector("use").setAttribute("href", "#i-" + name);
  return svg;
}

export function mark(state) {
  const cls = MARKS.has(state) ? state : "idle";
  return el("span", { class: "mark " + cls, attrs: { "aria-hidden": "true" } });
}

export function setMark(node, state) {
  const cls = MARKS.has(state) ? state : "idle";
  node.className = "mark " + cls;
}

export function chip(text, kind = "") {
  const cls = "chip" + (kind ? " " + kind : "");
  return el("span", { class: cls, text });
}

export function panel(title, { count, actions, id } = {}) {
  const countNode = el("span", {
    class: "panel-count",
    text: count === undefined || count === null ? "" : String(count),
  });
  const head = el(
    "div",
    { class: "panel-head" },
    el("h2", { class: "panel-title", text: title }),
    countNode,
    actions && actions.length ? el("div", { class: "panel-actions" }, actions) : null,
  );
  const body = el("div", { class: "panel-body" });
  const root = el("section", { class: "panel", id }, head, body);
  return { el: root, body, countNode };
}

export function notice(kind, text, { title, actions } = {}) {
  return el(
    "div",
    { class: "notice " + (kind || "info"), attrs: { role: kind === "danger" ? "alert" : "status" } },
    title ? el("div", { class: "notice-title", text: title }) : null,
    el("div", { class: "notice-text", text }),
    actions && actions.length ? el("div", { class: "notice-actions" }, actions) : null,
  );
}

export function empty(text, actionsOrOpts) {
  const isArray = Array.isArray(actionsOrOpts);
  const opts = !isArray && actionsOrOpts && typeof actionsOrOpts === "object" ? actionsOrOpts : {};
  const actions = isArray ? actionsOrOpts : opts.actions;
  const detail = opts.detail || "";
  const extra = opts.extra || null;
  return el(
    "div",
    { class: "empty" },
    el("p", { class: "empty-text", text }),
    detail ? el("p", { class: "empty-detail", text: detail }) : null,
    extra ? el("div", { class: "empty-extra" }, extra) : null,
    actions && actions.length ? el("div", { class: "actions" }, actions) : null,
  );
}

export function skeleton(rows = 3, label = "content") {
  const root = el(
    "div",
    { class: "skeleton", attrs: { "aria-busy": "true" } },
    el("span", { class: "sr-only", text: "Loading " + label }),
  );
  for (let i = 0; i < rows; i += 1) {
    root.append(el("div", { class: "skeleton-bar" }));
  }
  return root;
}

export function kv(pairs) {
  const list = el("dl", { class: "kv" });
  for (const [label, value] of pairs) {
    if (value === undefined || value === null || value === "") continue;
    list.append(el("dt", { text: label }), el("dd", null, value));
  }
  return list;
}

async function copyText(text) {
  if (navigator.clipboard && typeof navigator.clipboard.writeText === "function") {
    try {
      await navigator.clipboard.writeText(text);
      return true;
    } catch (_err) {
      // Fall through to temporary textarea fallback.
    }
  }
  try {
    const ta = document.createElement("textarea");
    ta.value = text;
    ta.setAttribute("readonly", "");
    ta.className = "sr-only";
    document.body.append(ta);
    ta.select();
    const ok = document.execCommand("copy");
    ta.remove();
    return Boolean(ok);
  } catch (_err) {
    return false;
  }
}

export function commandBox(command, { hint = "" } = {}) {
  const cmdText = String(command || "").trim();
  const copyBtn = el("button", {
    class: "btn sm",
    type: "button",
    text: "Copy",
    attrs: { "aria-label": "Copy command: " + cmdText },
  });
  let resetTimer = 0;
  copyBtn.addEventListener("click", async () => {
    const ok = await copyText(cmdText);
    copyBtn.textContent = ok ? "Copied" : "Copy failed";
    announce(ok ? "Copied command to clipboard." : "Could not copy command.");
    if (resetTimer) window.clearTimeout(resetTimer);
    resetTimer = window.setTimeout(() => {
      copyBtn.textContent = "Copy";
      resetTimer = 0;
    }, 1800);
  });

  return el(
    "div",
    { class: "cmd-box" },
    el(
      "div",
      { class: "cmd-row" },
      el("code", { class: "cmd-code", text: cmdText }),
      copyBtn,
    ),
    hint ? el("p", { class: "cmd-hint", text: hint }) : null,
  );
}

// --- Safety level helpers (one setting for the whole computer: safe, balanced, turbo) ---

function workLevelList(workLevel) {
  return workLevel && Array.isArray(workLevel.levels) ? workLevel.levels.filter((l) => l && l.id) : [];
}

export function workLevelTitle(workLevel, id) {
  const found = workLevelList(workLevel).find((l) => l.id === id);
  if (found && found.title) return found.title;
  const clean = String(id || "").trim();
  return clean ? clean.charAt(0).toUpperCase() + clean.slice(1) : "";
}

export function workLevelRaiseCommand(workLevel, id) {
  const cmds = workLevel && workLevel.raise_commands && typeof workLevel.raise_commands === "object"
    ? workLevel.raise_commands
    : {};
  const cmd = typeof cmds[id] === "string" ? cmds[id].trim() : "";
  return cmd || "eva level " + id;
}

// Returns null when the computer's safety level allows this factory level (or when that can not be told),
// otherwise the level it needs and the command to switch it on at the computer.
export function factoryLevelBlock(workLevel, factoryLevel) {
  const levels = workLevelList(workLevel);
  if (!levels.length) return null;
  const wanted = String(factoryLevel || "").trim().toLowerCase();
  const current = levels.find((l) => l.id === workLevel.level);
  if (!current || !Array.isArray(current.factory_levels)) return null;
  if (current.factory_levels.includes(wanted)) return null;
  const needs = levels.find((l) => Array.isArray(l.factory_levels) && l.factory_levels.includes(wanted));
  if (!needs) return null;
  const title = needs.title || workLevelTitle(workLevel, needs.id);
  const command = workLevelRaiseCommand(workLevel, needs.id);
  return {
    needsId: needs.id,
    needsTitle: title,
    command,
    text: "Needs " + title + ". Switch it on at the computer: " + command,
  };
}

// A plain error sentence plus, when the daemon names one, the command to run at the computer.
export function errorWithCommand(text, command, { kind = "danger", title } = {}) {
  const box = el("div", { class: "error-with-command" }, notice(kind, text, { title }));
  const cmd = String(command || "").trim();
  if (cmd) {
    box.append(commandBox(cmd, { hint: "Run this at the computer Eva runs on." }));
  }
  return box;
}

// --- Multi-question batch card (shared by Chat and waiting Runs) ---

export function initQuestionDraft(batch) {
  const draft = {};
  const questions = Array.isArray(batch && batch.questions) ? batch.questions : [];
  for (const q of questions) {
    if (!q || !q.id) continue;
    const options = Array.isArray(q.options) ? q.options : [];
    const recommended = options
      .filter((o) => o && o.recommended === true && (o.id || o.label))
      .map((o) => String(o.id || o.label));
    const selected = q.multi_select ? recommended : recommended.slice(0, 1);
    draft[q.id] = {
      selected,
      customText: "",
      useOther: false,
    };
  }
  return draft;
}

export function formatQuestionBatchAnswers(batch, response) {
  if (!batch || !response) return "";
  if (response.cancelled) return "Skipped questions.";
  const questions = Array.isArray(batch.questions) ? batch.questions : [];
  const answers = Array.isArray(response.answers) ? response.answers : [];
  const byId = new Map(answers.map((a) => [String(a.question_id || ""), a]));
  const lines = [];
  for (const q of questions) {
    if (!q || !q.id) continue;
    const ans = byId.get(String(q.id));
    if (!ans) continue;
    const options = Array.isArray(q.options) ? q.options : [];
    const optLabel = (id) => {
      const found = options.find((o) => o && (String(o.id) === String(id) || String(o.label) === String(id)));
      return found && found.label ? found.label : String(id);
    };
    const parts = [];
    if (Array.isArray(ans.selected) && ans.selected.length) {
      parts.push(ans.selected.map(optLabel).join(", "));
    }
    if (typeof ans.custom_text === "string" && ans.custom_text.trim()) {
      parts.push(ans.custom_text.trim());
    }
    if (parts.length) {
      const heading = q.header ? q.header + ": " + (q.prompt || "") : q.prompt || q.id;
      lines.push("- " + heading + " -> " + parts.join(" · "));
    }
  }
  return lines.join("\n");
}

function questionAnswerDisplay(q, response) {
  if (!response || response.cancelled) return "Skipped";
  const answers = Array.isArray(response.answers) ? response.answers : [];
  const ans = answers.find((a) => a && String(a.question_id) === String(q.id));
  if (!ans) return "No answer";
  const options = Array.isArray(q.options) ? q.options : [];
  const labelFor = (val) => {
    const found = options.find((o) => o && (String(o.id) === String(val) || String(o.label) === String(val)));
    return found && found.label ? found.label : String(val);
  };
  const parts = [];
  if (Array.isArray(ans.selected) && ans.selected.length) {
    parts.push(ans.selected.map(labelFor).join(", "));
  }
  if (typeof ans.custom_text === "string" && ans.custom_text.trim()) {
    parts.push(ans.custom_text.trim());
  }
  return parts.length ? parts.join(" · ") : "No answer";
}

export function buildQuestionBatchCard(
  batch,
  {
    draft = null,
    submitting = false,
    error = "",
    inline = false,
    submitLabel = "Submit answers",
    cancelLabel = "Skip / Cancel",
    hideCancel = false,
    onChangeDraft = null,
    onSubmit = null,
  } = {},
) {
  if (!batch || typeof batch !== "object") return null;
  const batchId = String(batch.id || "questions");
  const questions = Array.isArray(batch.questions) ? batch.questions.filter((q) => q && q.id) : [];
  const response = batch.response || batch._response || null;
  const rawStatus = String(
    batch.status || (response ? (response.cancelled ? "cancelled" : "answered") : "pending"),
  ).toLowerCase();
  const isPending = rawStatus === "pending";
  const isCancelled = rawStatus === "cancelled" || rawStatus === "skipped";

  const statusChip = isPending
    ? chip("Waiting for your answers", "warn")
    : isCancelled
      ? chip("Skipped", "")
      : chip("Answered", "ok");

  const card = el(
    "section",
    {
      class:
        "question-batch-card" +
        (inline ? " is-inline" : "") +
        (isPending ? "" : " is-answered"),
      attrs: {
        "aria-label": batch.title || "Questions for you",
        "data-question-batch-id": batchId,
        "data-question-batch-status": rawStatus,
      },
    },
    el(
      "div",
      { class: "question-batch-head" },
      el("span", {
        class: "question-batch-title",
        text: batch.title || (questions.length === 1 ? "Quick question" : "A few quick questions"),
      }),
      statusChip,
    ),
  );

  if (batch.intro && String(batch.intro).trim()) {
    card.append(el("p", { class: "question-batch-intro", text: String(batch.intro).trim() }));
  }

  // Answered / cancelled compact summary view
  if (!isPending) {
    const summaryList = el("dl", { class: "question-summary-list" });
    for (const q of questions) {
      const dt = el(
        "dt",
        { class: "question-summary-q" },
        q.header ? el("span", { class: "question-header-badge", text: q.header }) : null,
        el("span", { text: q.prompt || q.id }),
      );
      const dd = el("dd", {
        class: "question-summary-a",
        text: questionAnswerDisplay(q, response),
      });
      summaryList.append(dt, dd);
    }
    card.append(summaryList);
    return card;
  }

  // Interactive pending multi-question form
  const stateDraft = draft && typeof draft === "object" ? draft : initQuestionDraft(batch);
  const ensureEntry = (q) => {
    if (!stateDraft[q.id]) {
      const init = initQuestionDraft({ questions: [q] });
      stateDraft[q.id] = init[q.id] || { selected: [], customText: "", useOther: false };
    }
    return stateDraft[q.id];
  };
  const notifyDraft = () => {
    if (onChangeDraft) onChangeDraft(batchId, stateDraft);
  };

  const validationBox = el("div", {
    class: "question-validation-error",
    id: "qb-val-" + batchId,
    hidden: true,
    attrs: { role: "alert" },
  });

  const form = el("form", {
    class: "question-batch-form",
    attrs: { novalidate: "" },
    on: {
      submit: (ev) => {
        ev.preventDefault();
        if (submitting || !onSubmit) return;
        const answers = [];
        let firstMissingEl = null;
        for (const q of questions) {
          const entry = ensureEntry(q);
          const selected = Array.isArray(entry.selected) ? entry.selected.filter(Boolean) : [];
          const customText = typeof entry.customText === "string" ? entry.customText.trim() : "";
          const hasOptions = Array.isArray(q.options) && q.options.length > 0;
          const valid = selected.length > 0 || customText.length > 0;
          if (!valid) {
            if (!firstMissingEl) {
              firstMissingEl = form.querySelector('[data-question-id="' + q.id + '"]');
            }
          }
          answers.push({
            question_id: String(q.id),
            selected: hasOptions ? selected : [],
            custom_text: customText ? customText : null,
          });
        }
        if (firstMissingEl) {
          validationBox.textContent =
            "Please answer every question before submitting, or choose Skip / Cancel.";
          validationBox.hidden = false;
          const focusable = firstMissingEl.querySelector("input, textarea");
          if (focusable) focusable.focus({ preventScroll: false });
          return;
        }
        validationBox.hidden = true;
        onSubmit(batchId, { cancelled: false, answers });
      },
    },
  });

  questions.forEach((q, qIndex) => {
    const entry = ensureEntry(q);
    const options = Array.isArray(q.options) ? q.options.filter((o) => o && (o.id || o.label)) : [];
    const isMulti = Boolean(q.multi_select);
    const allowOther = q.allow_other !== false;
    const fieldName = "qb-" + batchId + "-" + q.id;

    const fieldset = el(
      "fieldset",
      {
        class: "question-item",
        attrs: { "data-question-id": String(q.id) },
      },
      el(
        "legend",
        { class: "question-item-head" },
        questions.length > 1
          ? el("span", { class: "question-index", text: String(qIndex + 1) + "." })
          : null,
        q.header ? el("span", { class: "question-header-badge", text: q.header }) : null,
        el("span", { class: "question-prompt", text: q.prompt || "" }),
        isMulti ? el("span", { class: "question-multi-hint", text: "Select one or more" }) : null,
      ),
    );

    if (options.length > 0) {
      const optList = el("div", { class: "question-options" });
      const optionRows = [];
      let otherRadioEl = null;
      let otherTextEl = null;

      const syncOptionClasses = () => {
        for (const row of optionRows) {
          row.labelEl.classList.toggle("is-selected", row.inputEl.checked);
        }
        if (otherRadioEl && otherRadioEl.parentElement) {
          otherRadioEl.parentElement.classList.toggle("is-selected", otherRadioEl.checked);
        }
      };

      for (const opt of options) {
        const optVal = String(opt.id || opt.label);
        const isChecked = entry.selected.includes(optVal);
        const inputEl = el("input", {
          type: isMulti ? "checkbox" : "radio",
          name: fieldName,
          value: optVal,
          checked: isChecked,
          disabled: Boolean(submitting),
          class: "question-option-input",
          on: {
            change: () => {
              validationBox.hidden = true;
              if (isMulti) {
                const next = new Set(entry.selected);
                if (inputEl.checked) next.add(optVal);
                else next.delete(optVal);
                entry.selected = Array.from(next);
              } else {
                entry.selected = inputEl.checked ? [optVal] : [];
                entry.useOther = false;
                if (otherRadioEl) otherRadioEl.checked = false;
              }
              syncOptionClasses();
              notifyDraft();
            },
          },
        });
        const labelEl = el(
          "label",
          { class: "question-option" + (isChecked ? " is-selected" : "") },
          inputEl,
          el(
            "span",
            { class: "question-option-body" },
            el(
              "span",
              { class: "question-option-top" },
              el("span", { class: "question-option-label", text: opt.label || optVal }),
              opt.recommended === true ? chip("Recommended", "accent") : null,
            ),
            opt.description
              ? el("span", { class: "question-option-desc", text: opt.description })
              : null,
          ),
        );
        optionRows.push({ labelEl, inputEl });
        optList.append(labelEl);
      }

      if (allowOther) {
        otherRadioEl = el("input", {
          type: isMulti ? "checkbox" : "radio",
          name: fieldName,
          value: "__other__",
          checked: Boolean(entry.useOther),
          disabled: Boolean(submitting),
          class: "question-option-input",
          on: {
            change: () => {
              validationBox.hidden = true;
              entry.useOther = otherRadioEl.checked;
              if (!isMulti && otherRadioEl.checked) {
                entry.selected = [];
                for (const row of optionRows) row.inputEl.checked = false;
              }
              syncOptionClasses();
              if (otherRadioEl.checked && otherTextEl) {
                otherTextEl.focus({ preventScroll: true });
              }
              notifyDraft();
            },
          },
        });
        otherTextEl = el("input", {
          type: "text",
          class: "question-other-input",
          value: entry.customText || "",
          disabled: Boolean(submitting),
          placeholder: q.placeholder || "Other (write your own answer…)",
          attrs: { "aria-label": "Custom answer for " + (q.header || q.prompt || q.id) },
          on: {
            input: (ev) => {
              validationBox.hidden = true;
              entry.customText = ev.target.value;
              if (ev.target.value.trim()) {
                entry.useOther = true;
                if (otherRadioEl) otherRadioEl.checked = true;
                if (!isMulti) {
                  entry.selected = [];
                  for (const row of optionRows) row.inputEl.checked = false;
                }
                syncOptionClasses();
              }
              notifyDraft();
            },
          },
        });
        const otherRow = el(
          "div",
          { class: "question-option question-other-row" + (entry.useOther ? " is-selected" : "") },
          otherRadioEl,
          el(
            "div",
            { class: "question-other-wrap" },
            el("span", { class: "question-option-label", text: "Other" }),
            otherTextEl,
          ),
        );
        optList.append(otherRow);
      }

      fieldset.append(optList);
    } else {
      fieldset.append(
        el("input", {
          type: "text",
          class: "question-text-input",
          value: entry.customText || "",
          disabled: Boolean(submitting),
          placeholder: q.placeholder || "Type your answer…",
          attrs: { "aria-label": q.prompt || q.header || "Answer" },
          on: {
            input: (ev) => {
              validationBox.hidden = true;
              entry.customText = ev.target.value;
              notifyDraft();
            },
          },
        }),
      );
    }

    form.append(fieldset);
  });

  form.append(validationBox);
  if (error) {
    form.append(notice("danger", error));
  }

  wireQuestionKeys(form, { submitting });
  form.append(
    el(
      "p",
      { class: "question-keys-hint", attrs: { "aria-hidden": "true" } },
      el("kbd", { class: "kbd", text: "↑" }),
      el("kbd", { class: "kbd", text: "↓" }),
      " choose · ",
      el("kbd", { class: "kbd", text: "1–9" }),
      " pick · ",
      el("kbd", { class: "kbd", text: "Enter" }),
      " send · ",
      el("kbd", { class: "kbd", text: "o" }),
      " own answer",
    ),
  );

  form.append(
    el(
      "div",
      { class: "question-batch-actions" },
      el("button", {
        class: "btn sm primary",
        type: "submit",
        disabled: Boolean(submitting),
        text: submitting ? "Sending…" : submitLabel,
        attrs: { "data-question-submit": batchId },
      }),
      !hideCancel
        ? el("button", {
            class: "btn sm",
            type: "button",
            disabled: Boolean(submitting),
            text: cancelLabel,
            attrs: { "data-question-cancel": batchId },
            on: {
              click: () => {
                if (!submitting && onSubmit) {
                  onSubmit(batchId, { cancelled: true, answers: [] });
                }
              },
            },
          })
        : null,
    ),
  );

  card.append(form);
  return card;
}

// Keyboard answering for question cards, the same keys in Chat and Work:
// Up/Down move between choices (a single choice is picked as you move), 1-9 pick a choice,
// Enter sends, "o" jumps to the write-your-own box, Esc in that box goes back to the choices.
function wireQuestionKeys(form, { submitting = false } = {}) {
  form.setAttribute("aria-keyshortcuts", "ArrowUp ArrowDown 1 2 3 4 5 6 7 8 9 Enter O");
  const currentFieldset = (target) => {
    const fs = target && target.closest ? target.closest("fieldset.question-item") : null;
    return fs || form.querySelector("fieldset.question-item");
  };
  const choiceInputs = (fs) =>
    fs ? Array.from(fs.querySelectorAll("input.question-option-input")).filter((n) => !n.disabled) : [];
  const pick = (input, { toggle = false } = {}) => {
    if (!input) return;
    if (input.type === "checkbox") {
      if (toggle) input.checked = !input.checked;
    } else {
      input.checked = true;
    }
    input.dispatchEvent(new Event("change", { bubbles: true }));
    input.focus({ preventScroll: false });
  };
  form.addEventListener("keydown", (ev) => {
    if (submitting || ev.defaultPrevented || ev.ctrlKey || ev.metaKey || ev.altKey) return;
    const target = ev.target;
    const typing =
      target &&
      (target.tagName === "TEXTAREA" || (target.tagName === "INPUT" && target.type === "text"));
    const fs = currentFieldset(target);
    if (typing) {
      if (ev.key === "Escape" && target.classList.contains("question-other-input")) {
        const inputs = choiceInputs(fs);
        if (inputs.length) {
          ev.preventDefault();
          inputs[0].focus({ preventScroll: true });
        }
      }
      return;
    }
    const inputs = choiceInputs(fs);
    if (ev.key === "ArrowDown" || ev.key === "ArrowUp") {
      if (!inputs.length) return;
      ev.preventDefault();
      const idx = inputs.indexOf(target);
      const step = ev.key === "ArrowDown" ? 1 : -1;
      const next = idx === -1 ? (step > 0 ? 0 : inputs.length - 1) : (idx + step + inputs.length) % inputs.length;
      const nextInput = inputs[next];
      if (nextInput.type === "radio" && nextInput.value !== "__other__") pick(nextInput);
      else nextInput.focus({ preventScroll: false });
      return;
    }
    if (/^[1-9]$/.test(ev.key)) {
      const real = inputs.filter((n) => n.value !== "__other__");
      const choice = real[Number(ev.key) - 1];
      if (!choice) return;
      ev.preventDefault();
      pick(choice, { toggle: true });
      return;
    }
    if (ev.key === "o" || ev.key === "O") {
      const other = fs ? fs.querySelector(".question-other-input, .question-text-input") : null;
      if (!other || other.disabled) return;
      ev.preventDefault();
      other.focus({ preventScroll: false });
      return;
    }
    if (ev.key === "Enter" && target && target.tagName === "INPUT") {
      ev.preventDefault();
      if (typeof form.requestSubmit === "function") form.requestSubmit();
      else form.dispatchEvent(new Event("submit", { cancelable: true, bubbles: true }));
    }
  });
}

// One question with plain choices (Work sessions and harness dialogs). It reuses the batch card,
// so the keys and look are the same as in Chat. `onSubmit` gets the answer as text.
export function buildChoiceQuestionCard({
  id = "question",
  title = "",
  message = "",
  options = [],
  allowCustom = true,
  busy = false,
  error = "",
  submitLabel = "Send answer",
  cancelLabel = "Skip",
  hideCancel = false,
  draft = null,
  onChangeDraft = null,
  onSubmit = null,
  onCancel = null,
} = {}) {
  const opts = (Array.isArray(options) ? options : [])
    .map((o) => (o && typeof o === "object" ? String(o.label || o.id || "") : String(o || "")))
    .filter((s) => s.trim());
  const batch = {
    id: String(id),
    title: title || "Question",
    status: "pending",
    questions: [
      {
        id: "answer",
        prompt: message || title || "",
        options: opts.map((label) => ({ id: label, label })),
        allow_other: allowCustom !== false,
      },
    ],
  };
  const card = buildQuestionBatchCard(batch, {
    draft,
    submitting: Boolean(busy),
    error,
    inline: true,
    submitLabel,
    cancelLabel,
    hideCancel: hideCancel || !onCancel,
    onChangeDraft,
    onSubmit: (_batchId, payload) => {
      if (payload && payload.cancelled) {
        if (onCancel) onCancel();
        return;
      }
      const ans = payload && Array.isArray(payload.answers) ? payload.answers[0] : null;
      const custom = ans && typeof ans.custom_text === "string" ? ans.custom_text.trim() : "";
      const picked = ans && Array.isArray(ans.selected) ? ans.selected.join(", ") : "";
      if (onSubmit) onSubmit(custom || picked);
    },
  });
  if (card) card.classList.add("is-choice");
  return card;
}
