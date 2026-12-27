// Shared UI component builders returning plain DOM nodes.

import { $, announce, el } from "./dom.js";
import { trialPage } from "./api.js";

const MARKS = new Set(["ok", "idle", "warn", "down", "busy"]);

export function icon(name, { large = false } = {}) {
  const tpl = $("icon-tpl");
  if (!tpl || !tpl.content || !tpl.content.firstElementChild) {
    return el("span", { class: large ? "icon lg" : "icon", attrs: { "aria-hidden": "true" } });
  }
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

// Render only the three built-in checks. An incomplete report, unknown check
// or stale daemon must never look like a pass.
export function offlineChecks({ running, error, report, onRun }) {
  const cases = [
    ["edit_timeout", "Read back an edit"],
    ["deferred_write", "Load a tool and write a file"],
    ["folder_memory", "Keep two folders separate after reopening"],
  ];
  const results = report?.checks;
  const complete = report?.offline === true && Array.isArray(results) && results.length === cases.length &&
    cases.every(([id]) => results.some(r => r?.id === id && typeof r.passed === "boolean")) &&
    Number.isSafeInteger(report.elapsed_ms) && report.elapsed_ms >= 0;
  const status = el("div", { class: "offline-result", attrs: { role: "status", "aria-live": "polite" } });
  if (running) status.append("Testing in temporary folders…");
  else if (error || (report && !complete)) status.append(notice("warn", error || "Incomplete report. Run the checks again."));
  else if (complete) {
    const n = results.filter(r => r.passed).length;
    status.append(el("strong", { text: (report.preview ? "Preview only · " : "") +
      n + " of " + cases.length + " passed · " + report.elapsed_ms + " ms" }));
    for (const [id, label] of cases) {
      const passed = results.find(r => r.id === id).passed;
      status.append(el("div", { class: "offline-line" }, chip(passed ? "Pass" : "Failed", passed ? "ok" : "warn"), label));
    }
  }
  return el("section", { class: "offline-checks", attrs: { "aria-label": "Offline checks" } },
    el("div", { class: "offline-caption" },
      el("div", { class: "row-main" },
        el("span", { class: "row-title", text: "Test files and folder memory" }),
        el("span", { class: "row-meta", text: "Uses made-up files and answers. No account, plugins or credits." })),
      el("button", { class: "btn sm", id: "run-offline-checks", type: "button", disabled: Boolean(running),
        text: running ? "Checking…" : report || error ? "Run again" : "Run offline checks", on: { click: onRun } })),
    status);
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

export async function copyText(text) {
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

// A regular terminal won't inherit the temporary home that launched this trial.
function installedCommand(command) {
  return trialPage && /^(?:\.[/\\])?eva(?:\.exe)?(?:\s|$)/i.test(command);
}

export function commandBox(command, { hint = "" } = {}) {
  const cmdText = String(command || "").trim();
  if (installedCommand(cmdText)) {
    return el("p", { class: "hint", text: "Terminal commands normally use your installed Eva. This trial runs separately." });
  }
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
  const command = trialPage ? "" : workLevelRaiseCommand(workLevel, needs.id);
  return {
    needsId: needs.id,
    needsTitle: title,
    command,
    text: command ? "Needs " + title + ". Switch it on at the computer: " + command
      : "Needs " + title + ". This trial uses " + workLevelTitle(workLevel, current.id) + ".",
  };
}

// A plain error sentence plus, when the daemon names one, the command to run at the computer.
export function errorWithCommand(text, command, { kind = "danger", title } = {}) {
  const cmd = String(command || "").trim();
  if (installedCommand(cmd) && String(text).includes(cmd)) {
    const level = cmd.match(/\slevel\s+(balanced|turbo)$/i);
    text = level ? "This action needs " + workLevelTitle(null, level[1].toLowerCase()) + " in this trial."
      : "This action needs an installed copy of Eva.";
  }
  const box = el("div", { class: "error-with-command" }, notice(kind, text, { title }));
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

// --- Custom accessible select popover (replaces raw OS <select> popups) ---

function normalizeSelectOptions(options) {
  return (Array.isArray(options) ? options : []).map((opt) => {
    if (opt && typeof opt === "object") {
      return {
        value: opt.value !== undefined ? String(opt.value) : String(opt.id || opt.label || ""),
        label: String(opt.label || opt.value || opt.id || ""),
        shortLabel: opt.shortLabel ? String(opt.shortLabel) : "",
        subtitle: opt.subtitle ? String(opt.subtitle) : "",
        group: opt.group ? String(opt.group) : "",
        badge: opt.badge ? String(opt.badge) : "",
        badgeKind: opt.badgeKind ? String(opt.badgeKind) : "",
        disabled: Boolean(opt.disabled),
      };
    }
    const text = String(opt ?? "");
    return { value: text, label: text, shortLabel: "", subtitle: "", group: "", badge: "", badgeKind: "", disabled: false };
  });
}

let closeActiveSelect = null;
let selectMenuId = 0;
export function customSelect({
  id = "",
  label = "",
  value = "",
  options = [],
  onChange = null,
  onOpen = null,
  align = "left",
  dropUp = false,
  compact = false,
  searchable = false,
  filterGroups = false,
  searchThreshold = 16,
  wideMenu = false,
  disabled = false,
  ariaLabel = "",
  ariaBusy = false,
  ariaInvalid = false,
  ariaDescribedby = "",
} = {}) {
  let opts = normalizeSelectOptions(options);
  let current = value !== undefined && value !== null ? String(value) : "";
  if (!opts.some((o) => o.value === current) && opts.length) {
    current = opts[0].value;
  }

  const baseRootClass =
    "custom-select" +
    (compact ? " is-compact" : "") +
    (wideMenu ? " is-wide-menu" : "") +
    (align === "right" ? " is-align-right" : "") +
    (dropUp ? " is-drop-up" : "");
  const root = el("div", { class: baseRootClass });

  const nativeSelect = el("select", {
    id: id || undefined,
    class: "sr-only",
    attrs: {
      "aria-hidden": "true",
      tabindex: "-1",
      ...(ariaBusy ? { "aria-busy": "true" } : {}),
      ...(ariaInvalid ? { "aria-invalid": "true" } : {}),
      ...(ariaDescribedby ? { "aria-describedby": ariaDescribedby } : {}),
    },
  });
  if (disabled) nativeSelect.disabled = true;
  root.append(nativeSelect);

  const labelNode = el("span", { class: "custom-select-label" });
  const chevron = el("span", { class: "custom-select-chevron" }, icon("chevron"));

  const trigger = el(
    "button",
    {
      type: "button",
      class: "custom-select-trigger",
      disabled: Boolean(disabled),
      attrs: {
        "aria-haspopup": "listbox",
        "aria-expanded": "false",
        "aria-label": ariaLabel || label || "Select option",
        ...(ariaBusy ? { "aria-busy": "true" } : {}),
        ...(ariaInvalid ? { "aria-invalid": "true" } : {}),
        ...(ariaDescribedby ? { "aria-describedby": ariaDescribedby } : {}),
      },
    },
    labelNode,
    chevron,
  );

  const menuId = "select-menu-" + (++selectMenuId);
  const listbox = el("div", {
    id: menuId,
    class: "select-popover",
    attrs: { role: "listbox", "aria-label": ariaLabel || label || "Options" },
    hidden: true,
  });
  let filterText = "";
  let visibleOpts = opts;
  const refilter = () => {
    activeIndex = -1;
    renderList();
    listbox.scrollTop = 0;
  };
  const groupFilter = searchable && filterGroups ? el("select", {
    class: "select-group-filter",
    attrs: { "aria-label": "Filter by source" },
    on: {
      change: () => { refilter(); searchInput.focus({ preventScroll: true }); },
      keydown: (ev) => { if (ev.key !== "Tab") ev.stopPropagation(); },
    },
  }) : null;
  const searchInput = searchable ? el("input", {
    type: "search",
    class: "select-search-input",
    placeholder: "Filter options…",
    attrs: { autocomplete: "off", spellcheck: "false", "aria-label": "Filter " + (ariaLabel || label || "options"),
      role: "combobox", "aria-expanded": "true", "aria-controls": menuId },
    on: {
      click: (ev) => ev.stopPropagation(),
      input: () => {
        filterText = searchInput.value;
        refilter();
      },
      keydown: (ev) => {
        if (ev.isComposing || ev.keyCode === 229) return;
        if (ev.key === "ArrowDown") {
          ev.preventDefault();
          moveActive(1);
        } else if (ev.key === "ArrowUp") {
          ev.preventDefault();
          moveActive(-1);
        } else if (ev.key === "Enter") {
          ev.preventDefault();
          const target = visibleOpts[activeIndex] && !visibleOpts[activeIndex].disabled
            ? visibleOpts[activeIndex]
            : visibleOpts.find((o) => !o.disabled);
          if (target) choose(target.value);
        } else if (ev.key === "Escape") {
          ev.stopPropagation();
          ev.preventDefault();
          setOpen(false);
          if (typeof trigger.focus === "function") trigger.focus({ preventScroll: true });
        }
      },
    },
  }) : null;
  const searchWrap = searchInput ? el("div", { class: "select-search-wrap" }, searchInput, groupFilter) : null;
  const optionsHost = el("div", { class: "select-options-list" });
  const threshold = Number.isInteger(searchThreshold) && searchThreshold >= 1 ? searchThreshold : 16;
  const showSearch = () => Boolean(searchWrap && opts.length >= threshold);

  let activeIndex = -1;
  let open = false;
  let builtOptions = null;
  let searchIndex;
  let rendered = 0;
  const pageSize = 48;

  const syncDisplay = () => {
    if (groupFilter) {
      const groups = [...new Set(opts.map(o => o.group).filter(Boolean))];
      const selectedGroup = groupFilter.value;
      groupFilter.hidden = groups.length < 2;
      groupFilter.replaceChildren(el("option", { value: "", text: "All sources" }),
        ...groups.map(group => el("option", { value: group, text: group })));
      groupFilter.value = groups.length > 1 && groups.includes(selectedGroup) ? selectedGroup : "";
    }
    const picked = opts.find((o) => o.value === current) || opts[0];
    labelNode.textContent = picked ? (picked.shortLabel || picked.label) : "Select…";
    if (picked) {
      trigger.title = [picked.label, picked.subtitle].filter(Boolean).join(" · ");
      trigger.setAttribute("aria-description", trigger.title);
    }
    if (builtOptions === opts) {
      nativeSelect.value = current;
      return;
    }
    builtOptions = opts;
    searchIndex = null;
    const builtNodes = [];
    let currentGroup = "";
    let groupEl = null;
    for (const o of opts) {
      const optNode = el("option", {
        value: o.value,
        text: o.label,
        disabled: o.disabled,
        selected: o.value === current,
      });
      if (o.group) {
        if (!groupEl || currentGroup !== o.group) {
          currentGroup = o.group;
          groupEl = el("optgroup", { attrs: { label: o.group } });
          builtNodes.push(groupEl);
        }
        groupEl.append(optNode);
      } else {
        currentGroup = "";
        groupEl = null;
        builtNodes.push(optNode);
      }
    }
    if (typeof nativeSelect.replaceChildren === "function") {
      nativeSelect.replaceChildren(...builtNodes);
    } else {
      nativeSelect.textContent = "";
      builtNodes.forEach((n) => nativeSelect.append(n));
    }
    nativeSelect.value = current;
  };

  const renderList = () => {
    const useSearch = showSearch();
    const terms = useSearch ? filterText.trim().toLowerCase().split(/\s+/).filter(Boolean) : [];
    const source = useSearch && groupFilter?.value;
    if (terms.length && !searchIndex) {
      searchIndex = opts.map(o => [o.label, o.shortLabel, o.value, o.group, o.subtitle, o.badge].join(" ").toLowerCase());
    }
    visibleOpts = terms.length || source
      ? opts.filter((o, i) => {
          if (source && o.group !== source) return false;
          return terms.every(t => searchIndex[i].includes(t));
        })
      : opts;
    // Keep the selected item visible on open even in very large catalogs.
    if (useSearch && !terms.length && !source && activeIndex >= pageSize) {
      const currentOption = visibleOpts[activeIndex];
      if (currentOption) {
        visibleOpts = [{ ...currentOption, group: "Current" }, ...visibleOpts.filter(o => o !== currentOption)];
        activeIndex = 0;
      }
    }
    if (activeIndex >= visibleOpts.length || (activeIndex < 0 && (terms.length || source))) {
      activeIndex = visibleOpts.findIndex((o) => !o.disabled);
    }
    if (useSearch && activeIndex >= 0) searchInput.setAttribute("aria-activedescendant", menuId + "-" + activeIndex);
    else searchInput?.removeAttribute("aria-activedescendant");
    const targetHost = useSearch ? optionsHost : listbox;
    if (useSearch) {
      if (!searchWrap.isConnected) listbox.replaceChildren(searchWrap, optionsHost);
      searchInput.placeholder = filterGroups ? "Search models…" : "Filter " + opts.length + " options…";
    } else if (searchWrap && searchWrap.isConnected) {
      listbox.replaceChildren();
    }
    if (typeof targetHost.replaceChildren === "function") targetHost.replaceChildren();
    else targetHost.textContent = "";
    rendered = 0;
    if (!visibleOpts.length) {
      targetHost.append(el("div", { class: "select-empty", text: filterGroups ? "No matching models." : "No matching options." }));
      return;
    }
    appendOptions(useSearch ? Math.max(pageSize, activeIndex + 1) : visibleOpts.length);
  };

  // Keep the native select and keyboard navigation complete. Build the much
  // heavier rows with icons and descriptions only as the user approaches them.
  function appendOptions(until) {
    const targetHost = showSearch() ? optionsHost : listbox;
    let lastGroup = visibleOpts[rendered - 1]?.group || "";
    for (; rendered < Math.min(until, visibleOpts.length); rendered++) {
      const idx = rendered;
      const opt = visibleOpts[idx];
      if (opt.group && opt.group !== lastGroup) {
        lastGroup = opt.group;
        targetHost.append(
          el("div", {
            class: "select-group-label",
            text: opt.group,
            attrs: { role: "presentation" },
          }),
        );
      } else if (!opt.group) {
        lastGroup = "";
      }
      const selected = opt.value === current;
      const btn = el(
        "button",
        {
          type: "button",
          id: menuId + "-" + idx,
          class: "select-option" + (idx === activeIndex ? " is-active" : ""),
          disabled: opt.disabled,
          attrs: {
            role: "option",
            tabindex: "-1",
            "aria-selected": selected ? "true" : "false",
            "aria-posinset": String(idx + 1),
            "aria-setsize": String(visibleOpts.length),
            "data-value": opt.value,
          },
          on: {
            click: (ev) => {
              ev.stopPropagation();
              if (opt.disabled) return;
              choose(opt.value);
            },
          },
        },
        el(
          "span",
          { class: "select-option-main" },
          el("span", { class: "select-option-title", text: opt.label }),
          opt.subtitle ? el("span", { class: "select-option-sub", text: opt.subtitle }) : null,
        ),
        opt.badge || selected
          ? el(
              "span",
              { class: "select-option-end" },
              opt.badge ? chip(opt.badge, opt.badgeKind) : null,
              selected ? el("span", { class: "select-option-check", text: "✓" }) : null,
            )
          : null,
      );
      targetHost.append(btn);
    }
  }
  listbox.addEventListener("scroll", () => {
    if (open && rendered < visibleOpts.length &&
        listbox.scrollTop + listbox.clientHeight >= listbox.scrollHeight - 240) {
      appendOptions(rendered + pageSize);
    }
  });

  // At most one menu is active. Repainting an account list must not retain
  // a document listener (and the detached page) per select for the whole visit.
  const closeMenu = () => setOpen(false);
  const focusOption = (node) => {
    if (!node?.focus) return;
    if (!showSearch()) node.focus({ preventScroll: true });
    if (!node.getBoundingClientRect) return;
    const rect = node.getBoundingClientRect();
    const box = listbox.getBoundingClientRect();
    const top = showSearch() ? searchWrap.getBoundingClientRect().bottom : box.top;
    if (rect.top < top) listbox.scrollTop += rect.top - top;
    if (rect.bottom > box.bottom) listbox.scrollTop += rect.bottom - box.bottom;
  };
  // Only measure open menus. Keep the list inside the viewport, including
  // compact phone layouts and editors that open near the top of a dialog.
  const placeMenu = () => {
    if (!open || !listbox.getBoundingClientRect) return;
    const host = root.closest("dialog[open]");
    const frame = host?.getBoundingClientRect();
    const top = frame?.top ?? document.getElementById("header")?.getBoundingClientRect().bottom ?? 0;
    const bottom = frame?.bottom ?? window.innerHeight;
    const box = root.getBoundingClientRect();
    const roomAbove = box.top - top - 8;
    const roomBelow = bottom - box.bottom - 8;
    const clip = (frame?.right ?? window.innerWidth) - 6;
    const left = (frame?.left ?? 0) + 6;
    const menu = listbox.getBoundingClientRect();
    const above = roomAbove < menu.height && roomBelow > roomAbove ? false
      : roomBelow < menu.height && roomAbove > roomBelow ? true : dropUp;
    const right = box.left + menu.width > clip && box.right - menu.width >= left
      ? true : box.right - menu.width < left ? false : align === "right";
    root.classList.toggle("is-drop-up", above);
    root.classList.toggle("is-align-right", right);
    const space = above ? roomAbove : roomBelow;
    listbox.classList.toggle("short-list", space < menu.height && space >= 150);
    listbox.classList.toggle("tight-list", space < menu.height && space < 150);
  };
  const outsideClick = ev => {
    if (!root.contains || !root.contains(ev.target)) setOpen(false);
  };
  const setOpen = (nextOpen) => {
    if (disabled) nextOpen = false;
    open = Boolean(nextOpen);
    if (open) {
      if (closeActiveSelect && closeActiveSelect !== closeMenu) closeActiveSelect();
      closeActiveSelect = closeMenu;
      document.addEventListener?.("click", outsideClick);
    } else {
      document.removeEventListener?.("click", outsideClick);
      if (closeActiveSelect === closeMenu) closeActiveSelect = null;
    }
    // Keep classes applied by the caller, including responsive grid placement.
    if (root.classList) root.classList.toggle("is-open", open);
    else root.className = baseRootClass + (open ? " is-open" : "");
    trigger.setAttribute("aria-expanded", open ? "true" : "false");
    listbox.hidden = !open;
    if (open) {
      filterText = "";
      if (groupFilter) groupFilter.value = "";
      if (searchInput) searchInput.value = "";
      if (onOpen) onOpen();
      activeIndex = opts.findIndex(o => !o.disabled && o.value === current);
      if (activeIndex < 0) activeIndex = opts.findIndex(o => !o.disabled);
      renderList();
      placeMenu();
      if (showSearch() && searchInput) {
        listbox.scrollTop = 0;
        searchInput.focus({ preventScroll: true });
      } else {
        const firstActive =
          (typeof listbox.querySelector === "function" &&
            (listbox.querySelector(".select-option.is-active") || listbox.querySelector(".select-option"))) ||
          null;
        focusOption(firstActive);
      }
    } else if (root.classList) {
      root.classList.toggle("is-drop-up", dropUp);
      root.classList.toggle("is-align-right", align === "right");
      listbox.classList.remove("short-list", "tight-list");
    }
  };

  const choose = (val, emit = true) => {
    const str = String(val);
    const changed = str !== current;
    current = str;
    syncDisplay();
    setOpen(false);
    if (typeof trigger.focus === "function") trigger.focus({ preventScroll: true });
    if (emit && changed && onChange) {
      onChange(current, opts.find((o) => o.value === current) || null);
    }
  };

  const moveActive = (delta) => {
    if (!visibleOpts.length) return;
    let idx = activeIndex;
    for (let step = 0; step < visibleOpts.length; step += 1) {
      idx = (idx + delta + visibleOpts.length) % visibleOpts.length;
      if (!visibleOpts[idx].disabled) {
        if (idx >= rendered) appendOptions(idx + pageSize);
        const nodes = typeof listbox.querySelectorAll === "function" ? listbox.querySelectorAll(".select-option") : [];
        nodes[activeIndex]?.classList?.remove("is-active");
        activeIndex = idx;
        nodes[idx]?.classList?.add("is-active");
        if (showSearch()) searchInput.setAttribute("aria-activedescendant", menuId + "-" + idx);
        focusOption(nodes[activeIndex]);
        return;
      }
    }
  };

  trigger.addEventListener("click", (ev) => {
    if (ev && typeof ev.stopPropagation === "function") ev.stopPropagation();
    setOpen(!open);
  });

  trigger.addEventListener("keydown", (ev) => {
    if (ev.key === "ArrowDown" || ev.key === "ArrowUp" || ev.key === "Enter" || ev.key === " ") {
      ev.preventDefault();
      setOpen(true);
    }
  });

  listbox.addEventListener("keydown", (ev) => {
    if (searchInput && ev.target === searchInput && ev.key !== "Tab") return;
    if (ev.key === "Tab" && groupFilter && showSearch() && !groupFilter.hidden &&
        ((ev.target === searchInput && !ev.shiftKey) || (ev.target === groupFilter && ev.shiftKey))) return;
    if (ev.key === "Tab") {
      // Return to the trigger so the browser tabs to the adjacent control.
      setOpen(false);
      trigger.focus({ preventScroll: true });
    } else if (ev.key === "Escape") {
      ev.stopPropagation();
      ev.preventDefault();
      setOpen(false);
      if (typeof trigger.focus === "function") trigger.focus({ preventScroll: true });
    } else if (ev.key === "ArrowDown") {
      ev.preventDefault();
      moveActive(1);
    } else if (ev.key === "ArrowUp") {
      ev.preventDefault();
      moveActive(-1);
    } else if (ev.key === "Home") {
      ev.preventDefault();
      activeIndex = -1;
      moveActive(1);
    } else if (ev.key === "End") {
      ev.preventDefault();
      activeIndex = 0;
      moveActive(-1);
    }
  });

  if (nativeSelect) {
    nativeSelect.addEventListener("change", (ev) => {
      const nextVal =
        ev && ev.target && ev.target.value !== undefined
          ? String(ev.target.value)
          : nativeSelect.value;
      if (nextVal !== current) {
        current = nextVal;
        nativeSelect.value = nextVal;
        syncDisplay();
        if (open) renderList();
        if (onChange) onChange(current, opts.find((o) => o.value === current) || null);
      }
    });
  }

  syncDisplay();
  root.append(trigger, listbox);
  root.getValue = () =>
    nativeSelect && nativeSelect.options && nativeSelect.options.length && nativeSelect.value !== undefined
      ? String(nativeSelect.value)
      : current;
  root.setValue = (nextVal) => {
    current = String(nextVal ?? "");
    syncDisplay();
    if (open) renderList();
  };
  root.setOptions = (nextOpts, nextVal) => {
    opts = normalizeSelectOptions(nextOpts);
    if (nextVal !== undefined) current = String(nextVal);
    else if (!opts.some((o) => o.value === current) && opts.length) current = opts[0].value;
    syncDisplay();
    if (open) {
      activeIndex = filterText || groupFilter?.value ? -1 : opts.findIndex(o => !o.disabled && o.value === current);
      renderList();
      placeMenu();
    }
  };
  return root;
}

// --- Reusable Tab Bar ---

export function tabBar({ id = "", items = [], active = "", onSelect = null, ariaLabel = "Sections" } = {}) {
  const root = el("div", {
    class: "tab-bar",
    id: id || undefined,
    attrs: { role: "tablist", "aria-label": ariaLabel },
  });
  for (const item of items) {
    if (!item || !item.id) continue;
    const isSel = item.id === active;
    const btn = el("button", {
      type: "button",
      id: item.btnId || undefined,
      class: "tab-btn",
      text: item.label || item.id,
      attrs: {
        role: "tab",
        "aria-selected": isSel ? "true" : "false",
        "data-tab": item.id,
      },
      on: {
        click: () => {
          for (const child of root.querySelectorAll(".tab-btn")) {
            child.setAttribute("aria-selected", child.dataset.tab === item.id ? "true" : "false");
          }
          if (onSelect) onSelect(item.id);
        },
      },
    });
    root.append(btn);
  }
  return root;
}

// --- Guided Multi-Step Wizard Dialog ---

export function stepWizardDialog({
  id = "step-wizard",
  title = "Setup",
  subtitle = "",
  steps = [],
  onClose = null,
  onDismiss = null,
  onCancel = null,
} = {}) {
  const existing = document.getElementById(id);
  if (existing) existing.remove();

  let stepIdx = 0;

  const dialog = el("dialog", {
    class: "dialog wizard-dialog",
    id,
    attrs: { "aria-labelledby": id + "-title" },
  });

  const headMain = el(
    "div",
    { class: "wizard-head-main" },
    el("h2", { class: "dialog-title", id: id + "-title", text: title }),
    subtitle ? el("p", { class: "wizard-subtitle", text: subtitle }) : null,
  );
  const closeBtn = el("button", {
    type: "button",
    class: "btn icon sm quiet",
    attrs: { "aria-label": "Close" },
  }, icon("close"));

  const head = el("div", { class: "dialog-head" }, headMain, closeBtn);
  const stepsBar = el("div", { class: "wizard-steps" });
  const body = el("div", { class: "dialog-body" });
  const backBtn = el("button", { type: "button", class: "btn", text: "Back" });
  const cancelBtn = el("button", { type: "button", class: "btn quiet", text: "Cancel" });
  const nextBtn = el("button", { type: "button", class: "btn primary", text: "Continue" });
  const foot = el(
    "div",
    { class: "wizard-foot" },
    backBtn,
    el("div", { class: "wizard-foot-actions" }, cancelBtn, nextBtn),
  );

  dialog.append(head, stepsBar, body, foot);
  document.body.append(dialog);

  const finishClose = () => {
    if (typeof dialog.close === "function" && dialog.open) dialog.close();
    dialog.remove();
    if (onClose) onClose();
  };

  // Escape and the close button leave the wizard. Cancel gives its contents up.
  const dismiss = () => {
    if (onDismiss) onDismiss();
    finishClose();
  };
  closeBtn.addEventListener("click", dismiss);
  cancelBtn.addEventListener("click", () => {
    if (onCancel) onCancel();
    finishClose();
  });
  dialog.addEventListener("cancel", (ev) => {
    ev.preventDefault();
    dismiss();
  });

  const renderStep = () => {
    stepsBar.textContent = "";
    steps.forEach((s, i) => {
      const cls =
        "wizard-step-pill" +
        (i === stepIdx ? " is-current" : i < stepIdx ? " is-done" : "");
      stepsBar.append(
        el("span", { class: cls, text: String(i + 1) + ". " + (s.title || "Step") }),
      );
    });

    const cur = steps[stepIdx] || {};
    body.textContent = "";
    if (typeof cur.render === "function") {
      const node = cur.render({
        next: () => nextBtn.click(),
        back: () => backBtn.click(),
        close: finishClose,
        refreshFooter: syncButtons,
      });
      if (node) body.append(node);
    }
    syncButtons();
  };

  const syncButtons = () => {
    const cur = steps[stepIdx] || {};
    backBtn.hidden = stepIdx === 0 || cur.hideBack === true;
    nextBtn.hidden = cur.hideNext === true;
    nextBtn.textContent =
      cur.nextLabel || (stepIdx >= steps.length - 1 ? "Done" : "Continue");
    nextBtn.disabled = typeof cur.canProceed === "function" ? !cur.canProceed() : false;
  };

  backBtn.addEventListener("click", () => {
    if (stepIdx > 0) {
      stepIdx -= 1;
      renderStep();
    }
  });

  nextBtn.addEventListener("click", async () => {
    const cur = steps[stepIdx] || {};
    if (typeof cur.onNext === "function") {
      nextBtn.disabled = true;
      const ok = await cur.onNext({ close: finishClose, refreshFooter: syncButtons });
      if (ok === false) {
        syncButtons();
        return;
      }
    }
    if (stepIdx < steps.length - 1) {
      stepIdx += 1;
      renderStep();
    } else {
      finishClose();
    }
  });

  renderStep();
  if (typeof dialog.showModal === "function") dialog.showModal();
  else dialog.setAttribute("open", "");
  return { dialog, close: finishClose, goTo: (idx) => { stepIdx = idx; renderStep(); }, refresh: renderStep };
}
