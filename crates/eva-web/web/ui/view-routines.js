// Routines view: scheduled read-only tasks Eva runs on a schedule.

import { clear, el, formatDateTime, formatDuration } from "./dom.js";
import { mark, notice, panel, skeleton } from "./components.js";
import { renderMarkdown } from "./markdown.js";
import { buildWhatEvaDid } from "./view-chat.js";
import { routineTemplates } from "./routine-templates.js";
import { pluginAccountsList } from "./view-plugins.js";

const EXAMPLE_PROMPTS = [
  "Every weekday at 07:30, check overnight runs in demo-repo and list anything waiting for me",
  "Every 6 hours, summarize open pull requests and recent build failures",
  "When a run fails, read its report and tell me what went wrong",
];

const OUTCOME_INFO = {
  done: { label: "Done", mark: "ok" },
  failed: { label: "Failed", mark: "down" },
  skipped: { label: "Skipped because the last run was still going", mark: "warn" },
  missed: { label: "Missed while Eva was off", mark: "warn" },
  interrupted: { label: "Interrupted by a restart", mark: "warn" },
  stopped: { label: "Stopped", mark: "idle" },
  running: { label: "Running…", mark: "busy" },
};

export function routineOutcomeInfo(outcome) {
  const key = String(outcome || "").toLowerCase();
  return OUTCOME_INFO[key] || { label: "Never run", mark: "idle" };
}

function countRefusedSteps(run) {
  if (!run || !Array.isArray(run.refused)) return 0;
  return run.refused.filter((s) => typeof s === "string" && s.trim()).length;
}

export function routineRunOutcome(run) {
  if (!run) return { label: "Never run", mark: "idle" };
  const key = String(run.outcome || "").toLowerCase();
  const refusedCount = countRefusedSteps(run);
  if (key === "done" && refusedCount > 0) {
    return {
      label:
        refusedCount === 1
          ? "Done, 1 step not run"
          : "Done, " + refusedCount + " steps not run",
      mark: "idle",
    };
  }
  return routineOutcomeInfo(run.outcome);
}

export function routineRunMarkState(run) {
  return routineRunOutcome(run).mark;
}

export function formatScheduleWords(schedule) {
  if (!schedule || typeof schedule !== "object") return "By hand";
  const kind = String(schedule.kind || "manual").toLowerCase();
  if (kind === "daily") {
    const t = typeof schedule.time === "string" && schedule.time.trim() ? schedule.time.trim() : "08:00";
    return "Every day at " + t;
  }
  if (kind === "weekdays") {
    const t = typeof schedule.time === "string" && schedule.time.trim() ? schedule.time.trim() : "08:00";
    return "Weekdays at " + t;
  }
  if (kind === "every_hours") {
    const n = Number(schedule.hours);
    const hrs = Number.isFinite(n) && n >= 1 ? Math.round(n) : 6;
    return hrs === 1 ? "Every hour" : "Every " + hrs + " hours";
  }
  if (kind === "after_run") {
    const when = String(schedule.when || "any").toLowerCase();
    if (when === "failed") return "After a run fails";
    if (when === "done") return "After a run succeeds";
    return "After each run";
  }
  return "By hand";
}

function formatLocalTime24(date) {
  try {
    return new Intl.DateTimeFormat(undefined, {
      hour: "2-digit",
      minute: "2-digit",
      hour12: false,
    }).format(date);
  } catch (_err) {
    const hh = String(date.getHours()).padStart(2, "0");
    const mm = String(date.getMinutes()).padStart(2, "0");
    return hh + ":" + mm;
  }
}

export function formatNextRun(iso, nowMs = Date.now()) {
  if (!iso) return "";
  const ts = Date.parse(String(iso));
  if (!Number.isFinite(ts)) return "";
  const date = new Date(ts);
  const now = new Date(nowMs);
  const timeStr = formatLocalTime24(date);

  const sameDay = (a, b) =>
    a.getFullYear() === b.getFullYear() &&
    a.getMonth() === b.getMonth() &&
    a.getDate() === b.getDate();

  if (sameDay(date, now)) {
    return "Today at " + timeStr;
  }
  const tomorrow = new Date(now.getFullYear(), now.getMonth(), now.getDate() + 1);
  if (sameDay(date, tomorrow)) {
    return "Tomorrow at " + timeStr;
  }
  try {
    const dayPart = new Intl.DateTimeFormat(undefined, {
      weekday: "short",
      month: "short",
      day: "numeric",
    }).format(date);
    return dayPart + " at " + timeStr;
  } catch (_err) {
    return date.toISOString().slice(0, 10) + " at " + timeStr;
  }
}

function browserTimeZone() {
  try {
    return Intl.DateTimeFormat().resolvedOptions().timeZone || "";
  } catch (_err) {
    return "";
  }
}

function browserOffsetString(now = new Date()) {
  const mins = -now.getTimezoneOffset();
  const sign = mins >= 0 ? "+" : "-";
  const abs = Math.abs(mins);
  const hh = String(Math.floor(abs / 60)).padStart(2, "0");
  const mm = String(abs % 60).padStart(2, "0");
  return sign + hh + ":" + mm;
}

function daemonTimezoneDiffers(daemonTz) {
  const clean = String(daemonTz || "").trim();
  if (!clean) return false;
  const localTz = browserTimeZone();
  if (localTz && clean.toLowerCase() === localTz.toLowerCase()) return false;
  const offset = browserOffsetString();
  if (clean === offset || clean === "UTC" + offset) return false;
  if ((clean.toUpperCase() === "UTC" || clean.toUpperCase() === "ETC/UTC" || clean === "Z") && offset === "+00:00") {
    return false;
  }
  return true;
}

function resolveAgentName(agentId, dots) {
  const id = String(agentId || "eva").trim() || "eva";
  if (Array.isArray(dots)) {
    const found = dots.find((d) => d && d.id === id);
    if (found && found.name) return found.name;
  }
  return id === "eva" ? "Eva" : id;
}

function addedPluginAccounts(pluginsData) {
  const options = new Map();
  for (const app of pluginsData?.plugins || []) {
    if (!app || app.preview || !app.added) continue;
    for (const account of pluginAccountsList(app)) {
      const label = [app.label, account.label].filter((name,i,a) => name && a.indexOf(name) === i).join(" · ");
      options.set(account.id,{id:account.id,label:label || account.id, ready:account.ready !== false});
    }
  }
  return [...options.values()];
}
function runDurationText(run) {
  if (!run) return "";
  if (String(run.outcome || "").toLowerCase() === "running" || !run.finished_at) {
    return "Running…";
  }
  const start = Date.parse(run.started_at || "");
  const end = Date.parse(run.finished_at || "");
  if (!Number.isFinite(start) || !Number.isFinite(end) || end < start) return "";
  const secs = (end - start) / 1000;
  if (secs < 1) return "<1s";
  return formatDuration(secs);
}

function matchesFieldError(errorField, target) {
  const f = String(errorField || "").trim().toLowerCase();
  if (!f) return false;
  if (f === target) return true;
  if (target === "schedule" && f.startsWith("schedule")) return true;
  return false;
}

function buildMakePromptCard({
  promptText,
  draftLoading,
  draftError,
  showCancel,
  onPromptInput,
  onUseExample,
  onContinue,
  onCancel,
}) {
  const inputId = "routine-draft-input";
  const textarea = el("textarea", {
    id: inputId,
    class: "routine-draft-textarea",
    rows: 2,
    value: promptText || "",
    placeholder: "e.g. Every weekday at 07:30, summarize overnight runs in demo-repo",
    disabled: Boolean(draftLoading),
    on: {
      input: (ev) => onPromptInput(ev.target.value),
    },
  });

  const examplesRow = el("div", { class: "routine-examples" });
  for (const sentence of EXAMPLE_PROMPTS) {
    examplesRow.append(
      el("button", {
        class: "routine-example-chip",
        type: "button",
        text: sentence,
        disabled: Boolean(draftLoading),
        on: {
          click: () => {
            textarea.value = sentence;
            onUseExample(sentence);
            textarea.focus();
          },
        },
      }),
    );
  }

  const form = el(
    "form",
    {
      class: "routine-draft-form",
      attrs: { novalidate: "" },
      on: {
        submit: (ev) => {
          ev.preventDefault();
          onContinue(textarea.value);
        },
      },
    },
    el(
      "div",
      { class: "field" },
      el("label", { class: "field-label", attrs: { for: inputId }, text: "What should Eva do, and when?" }),
      textarea,
      examplesRow,
    ),
    draftError ? notice("danger", draftError) : null,
    el(
      "div",
      { class: "actions" },
      el("button", {
        class: "btn primary",
        type: "submit",
        id: "routine-draft-continue",
        disabled: Boolean(draftLoading),
        text: draftLoading ? "Reading…" : "Continue",
      }),
      showCancel
        ? el("button", {
            class: "btn",
            type: "button",
            disabled: Boolean(draftLoading),
            text: "Cancel",
            on: { click: onCancel },
          })
        : null,
    ),
  );

  return el("section", { class: "panel routine-make-panel" }, el("div", { class: "panel-body" }, form));
}

function buildRoutineEditorForm({
  editor,
  dots,
  agentSettings,
  addedPlugins,
  saving,
  saveError,
  saveErrorField,
  onFieldChange,
  onScheduleKindChange,
  onTogglePlugin,
  onSubmit,
  onCancel,
}) {
  const isEdit = Boolean(editor && editor.mode === "edit");
  const titleText = isEdit ? "Edit routine" : "Check routine details";
  const formPanel = panel(titleText);

  const nameErr = matchesFieldError(saveErrorField, "name") ? saveError : "";
  const promptErr = matchesFieldError(saveErrorField, "prompt") ? saveError : "";
  const agentErr = matchesFieldError(saveErrorField, "agent") ? saveError : "";
  const scheduleErr = matchesFieldError(saveErrorField, "schedule") ? saveError : "";
  const pluginsErr = matchesFieldError(saveErrorField, "plugins") ? saveError : "";
  const hasFieldError = Boolean(nameErr || promptErr || agentErr || scheduleErr || pluginsErr);
  const generalError = saveError && !hasFieldError ? saveError : "";

  if (editor.understood && !isEdit) {
    formPanel.body.append(
      el("p", {
        class: "routine-understood",
        text: "Understood: " + editor.understood,
      }),
    );
  }

  const enabledDots = Array.isArray(dots) ? dots.filter((d) => d && d.enabled !== false) : [];
  const agentOptions = enabledDots.length ? enabledDots : [{ id: "eva", name: "Eva" }];
  const currentAgent = editor.agent || "eva";
  const hasCurrentAgent = agentOptions.some((d) => d.id === currentAgent);
  const allAgents = hasCurrentAgent
    ? agentOptions
    : [...agentOptions, { id: currentAgent, name: resolveAgentName(currentAgent, dots) }];

  const agentSelect = el(
    "select",
    {
      id: "routine-field-agent",
      disabled: Boolean(saving),
      attrs: agentErr ? { "aria-invalid": "true" } : undefined,
      on: { change: (ev) => onFieldChange("agent", ev.target.value) },
    },
    allAgents.map((d) =>
      el("option", {
        value: d.id,
        selected: d.id === currentAgent,
        text: d.name || d.id,
      }),
    ),
  );

  const scheduleKind = String((editor.schedule && editor.schedule.kind) || "manual");
  const scheduleTime = (editor.schedule && editor.schedule.time) || "08:00";
  const scheduleHours =
    editor.schedule && Number.isFinite(Number(editor.schedule.hours))
      ? String(editor.schedule.hours)
      : "6";
  const scheduleWhenRaw = String((editor.schedule && editor.schedule.when) || "any").toLowerCase();
  const scheduleWhen = ["any", "failed", "done"].includes(scheduleWhenRaw) ? scheduleWhenRaw : "any";

  const scheduleSelect = el(
    "select",
    {
      id: "routine-field-schedule-kind",
      disabled: Boolean(saving),
      attrs: scheduleErr ? { "aria-invalid": "true" } : undefined,
      on: { change: (ev) => onScheduleKindChange(ev.target.value) },
    },
    [
      el("option", { value: "manual", selected: scheduleKind === "manual", text: "Only when you start it" }),
      el("option", { value: "daily", selected: scheduleKind === "daily", text: "Every day at" }),
      el("option", { value: "weekdays", selected: scheduleKind === "weekdays", text: "Weekdays at" }),
      el("option", { value: "every_hours", selected: scheduleKind === "every_hours", text: "Every N hours" }),
      el("option", { value: "after_run", selected: scheduleKind === "after_run", text: "After a run" }),
    ],
  );

  const scheduleControls = el("div", { class: "routine-schedule-row" }, scheduleSelect);
  if (scheduleKind === "daily" || scheduleKind === "weekdays") {
    scheduleControls.append(
      el("input", {
        id: "routine-field-schedule-time",
        class: "routine-time-input",
        type: "time",
        value: scheduleTime,
        disabled: Boolean(saving),
        attrs: {
          "aria-label": "Time of day",
          ...(scheduleErr ? { "aria-invalid": "true" } : {}),
        },
        on: {
          input: (ev) => onFieldChange("schedule_time", ev.target.value),
          change: (ev) => onFieldChange("schedule_time", ev.target.value),
        },
      }),
    );
  } else if (scheduleKind === "every_hours") {
    scheduleControls.append(
      el(
        "div",
        { class: "routine-hours-wrap" },
        el("input", {
          id: "routine-field-schedule-hours",
          class: "routine-hours-input",
          type: "number",
          min: 1,
          max: 168,
          step: 1,
          value: scheduleHours,
          disabled: Boolean(saving),
          attrs: {
            "aria-label": "Hours between runs",
            ...(scheduleErr ? { "aria-invalid": "true" } : {}),
          },
          on: {
            input: (ev) => onFieldChange("schedule_hours", ev.target.value),
            change: (ev) => onFieldChange("schedule_hours", ev.target.value),
          },
        }),
        el("span", { class: "routine-hours-unit", text: "hours" }),
      ),
    );
  } else if (scheduleKind === "after_run") {
    scheduleControls.append(
      el(
        "select",
        {
          id: "routine-field-schedule-when",
          disabled: Boolean(saving),
          attrs: {
            "aria-label": "Which runs",
            ...(scheduleErr ? { "aria-invalid": "true" } : {}),
          },
          on: { change: (ev) => onFieldChange("schedule_when", ev.target.value) },
        },
        [
          el("option", { value: "any", selected: scheduleWhen === "any", text: "Each run" }),
          el("option", { value: "failed", selected: scheduleWhen === "failed", text: "Only when a run fails" }),
          el("option", { value: "done", selected: scheduleWhen === "done", text: "Only when a run succeeds" }),
        ],
      ),
    );
  }

  const scheduleUnsureNote = editor.unsure
    ? el("span", {
        class: "routine-unsure-note",
        text: "Eva was not sure about the schedule and picked Only when you start it. Change it here if you want it to run automatically.",
      })
    : null;

  const selectedPlugins = new Set(Array.isArray(editor.plugins) ? editor.plugins : []);
  const allowed = agentSettings[currentAgent]?.options?.tools?.accounts;
  const accounts = [...addedPlugins];
  for (const id of selectedPlugins) {
    if (!accounts.some(account=>account.id===id)) accounts.push({id,label:"Unavailable account",ready:false});
  }
  let pluginsField = null;
  if (accounts.length > 0 || pluginsErr) {
    const list = el("div", { class: "routine-plugins-list" });
    for (const acc of accounts) {
      const blocked = Array.isArray(allowed) && !allowed.includes(acc.id);
      const reason = blocked ? "Unavailable to this agent. Review Skills & apps in Agents." :
        !acc.ready ? "Check this account in Connections." : "";
      const checkId = "routine-plugin-" + acc.id;
      const isChecked = selectedPlugins.has(acc.id);
      list.append(
        el(
          "label",
          { class: "routine-plugin-option", attrs: { for: checkId } },
          el("input", {
            id: checkId,
            type: "checkbox",
            checked: isChecked,
            disabled: Boolean(saving) || (!!reason && !isChecked),
            on: { change: (ev) => {
              onTogglePlugin(acc.id, ev.target.checked);
              if (reason && !ev.target.checked) ev.target.disabled=true;
            } },
          }),
          el(
            "span",
            { class: "routine-plugin-option-text" },
            el("span", { class: "routine-plugin-option-name", text: acc.label }),
            el("span", {
              class: "routine-plugin-option-note",
              text: reason || "Only tools allowed to run without asking are used.",
            }),
          ),
        ),
      );
    }
    pluginsField = el(
      "fieldset",
      { class: "field routine-plugins-fieldset" },
      el("legend", { class: "field-label", text: "Plugin accounts" }),
      list,
      pluginsErr ? el("small", { class: "field-error", text: pluginsErr }) : null,
    );
  }

  const form = el(
    "form",
    {
      class: "routine-editor-form",
      id: "routine-editor-form",
      attrs: { novalidate: "" },
      on: {
        submit: (ev) => {
          ev.preventDefault();
          onSubmit();
        },
      },
    },
    generalError ? notice("danger", generalError) : null,
    el(
      "div",
      { class: "field" },
      el("label", { class: "field-label", attrs: { for: "routine-field-name" }, text: "Name" }),
      el("input", {
        id: "routine-field-name",
        type: "text",
        value: editor.name || "",
        disabled: Boolean(saving),
        attrs: nameErr ? { "aria-invalid": "true" } : undefined,
        on: { input: (ev) => onFieldChange("name", ev.target.value) },
      }),
      nameErr ? el("small", { class: "field-error", text: nameErr }) : null,
    ),
    el(
      "div",
      { class: "field" },
      el("label", { class: "field-label", attrs: { for: "routine-field-prompt" }, text: "Request" }),
      el("textarea", {
        id: "routine-field-prompt",
        rows: 3,
        value: editor.prompt || "",
        disabled: Boolean(saving),
        attrs: promptErr ? { "aria-invalid": "true" } : undefined,
        on: { input: (ev) => onFieldChange("prompt", ev.target.value) },
      }),
      promptErr ? el("small", { class: "field-error", text: promptErr }) : null,
    ),
    el(
      "div",
      { class: "field" },
      el("label", { class: "field-label", attrs: { for: "routine-field-agent" }, text: "Agent" }),
      agentSelect,
      agentErr ? el("small", { class: "field-error", text: agentErr }) : null,
    ),
    el(
      "div",
      { class: "field" },
      el("label", {
        class: "field-label",
        attrs: { for: "routine-field-schedule-kind" },
        text: "Schedule",
      }),
      el("div", { class: "routine-schedule-field" }, scheduleControls, scheduleUnsureNote),
      scheduleErr ? el("small", { class: "field-error", text: scheduleErr }) : null,
    ),
    pluginsField,
    el("p", {class:"hint",text:"Routines use Eva Native and the agent’s workspace. They can read from selected accounts. They cannot take control of a screen, use private chat notes or approve changes."}),
    el(
      "div",
      { class: "actions" },
      el("button", {
        class: "btn primary",
        type: "submit",
        id: "routine-save-btn",
        disabled: Boolean(saving),
        text: saving ? "Saving…" : isEdit || !editor.template ? "Save" : "Create routine",
      }),
      !isEdit && el("button", {
        type:"button",class:"btn",id:"routine-save-paused-btn",disabled:Boolean(saving),
        text:"Save paused",on:{click:()=>onSubmit(true)},
      }),
      el("button", {
        class: "btn",
        type: "button",
        disabled: Boolean(saving),
        text: "Cancel",
        on: { click: onCancel },
      }),
    ),
  );

  formPanel.body.append(form);
  return formPanel.el;
}

function buildRunTriggerLine(trigger) {
  if (!trigger || typeof trigger !== "object") return null;
  if (String(trigger.kind || "").toLowerCase() !== "run") return null;
  const runId = typeof trigger.run_id === "string" ? trigger.run_id.trim() : "";
  if (!runId) return null;
  const triggerOutcome = String(trigger.outcome || "").toLowerCase();
  const suffix =
    triggerOutcome === "failed"
      ? " failed"
      : triggerOutcome === "done"
        ? " succeeded"
        : "";
  return el(
    "p",
    { class: "routine-run-trigger" },
    "Started after run ",
    el("a", {
      class: "link routine-run-trigger-link",
      href: "#/runs/" + encodeURIComponent(runId),
      text: runId,
    }),
    suffix,
  );
}

function buildRunHistoryItem(run, routineAgent, onOpenInChat) {
  const outcomeKey = String(run.outcome || "").toLowerCase();
  const outcome = routineRunOutcome(run);
  const dotState = outcome.mark;
  const isFailed = outcomeKey === "failed";
  const when = formatDateTime(run.started_at || run.scheduled_for) || "Unknown time";
  const dur = runDurationText(run);
  const triggerNode = buildRunTriggerLine(run.trigger);
  const whatEvaDid = buildWhatEvaDid(run.tools_used);
  const refused = Array.isArray(run.refused)
    ? run.refused.filter((s) => typeof s === "string" && s.trim())
    : [];

  let summaryNode = null;
  if (run.summary) {
    summaryNode = el("div", {
      class: "routine-run-summary md-body" + (isFailed ? " is-failed" : ""),
    });
    summaryNode.append(renderMarkdown(run.summary));
  }

  const refusedNode = refused.length
    ? el(
        "div",
        { class: "routine-run-refused" },
        el("span", {
          class: "routine-run-refused-label",
          text: "Not done because nobody was there to approve",
        }),
        el(
          "ul",
          { class: "routine-run-refused-list" },
          refused.map((line) => el("li", { text: line })),
        ),
      )
    : null;

  return el(
    "li",
    { class: "routine-run-item", attrs: { "data-run-id": run.id || "" } },
    el(
      "div",
      { class: "routine-run-head" },
      el(
        "span",
        { class: "routine-run-outcome" },
        mark(dotState),
        el("span", { class: "routine-run-outcome-text", text: outcome.label }),
      ),
      el(
        "span",
        { class: "routine-run-timing" },
        el("span", { text: when }),
        dur ? el("span", { class: "routine-run-sep", text: "·" }) : null,
        dur ? el("span", { text: dur }) : null,
      ),
    ),
    triggerNode,
    summaryNode,
    whatEvaDid,
    refusedNode,
    run.thread_id
      ? el(
          "div",
          { class: "routine-run-actions" },
          el("button", {
            class: "btn link sm",
            type: "button",
            text: "Read the whole answer",
            on: { click: () => onOpenInChat(routineAgent || "eva", run.thread_id) },
          }),
        )
      : null,
  );
}

function buildRoutineRow({
  routine,
  dots,
  isExpanded,
  runsState,
  toggling,
  starting,
  stopping,
  confirmingDelete,
  deleting,
  actionError,
  onToggleExpand,
  onToggleEnabled,
  onRunNow,
  onStop,
  onEdit,
  onRequestDelete,
  onCancelDelete,
  onConfirmDelete,
  onOpenInChat,
}) {
  const id = routine.id || "";
  const isRunning = Boolean(
    routine.last_run && String(routine.last_run.outcome || "").toLowerCase() === "running",
  );
  const outcome = routine.last_run
    ? routineRunOutcome(routine.last_run)
    : { label: "Never run", mark: "idle" };
  const outcomeMark = outcome.mark;
  const scheduleKind = String((routine.schedule && routine.schedule.kind) || "manual").toLowerCase();
  const scheduleWords = formatScheduleWords(routine.schedule);
  const nextRunText =
    routine.enabled && scheduleKind !== "after_run" && routine.next_run_at
      ? formatNextRun(routine.next_run_at)
      : "";
  const switchId = "routine-enable-" + id;

  const toggleSwitch = el(
    "label",
    {
      class: "routine-switch",
      attrs: { for: switchId },
      on: { click: (ev) => ev.stopPropagation() },
    },
    el("input", {
      type: "checkbox",
      id: switchId,
      class: "routine-switch-input",
      checked: Boolean(routine.enabled),
      disabled: Boolean(toggling),
      attrs: {
        role: "switch",
        "aria-checked": String(Boolean(routine.enabled)),
        "aria-label": (routine.enabled ? "Turn off " : "Turn on ") + (routine.name || "routine"),
      },
      on: {
        change: (ev) => onToggleEnabled(routine, ev.target.checked),
      },
    }),
    el("span", { class: "routine-switch-track", attrs: { "aria-hidden": "true" } }),
  );

  const runActionBtn = isRunning
    ? el("button", {
        class: "btn sm",
        type: "button",
        disabled: Boolean(stopping),
        text: stopping ? "Stopping…" : "Stop",
        attrs: { "aria-label": "Stop " + (routine.name || "routine") },
        on: {
          click: (ev) => {
            ev.stopPropagation();
            onStop(routine);
          },
        },
      })
    : el("button", {
        class: "btn sm",
        type: "button",
        disabled: Boolean(starting),
        text: starting ? "Starting…" : "Run now",
        attrs: { "aria-label": "Run " + (routine.name || "routine") + " now" },
        on: {
          click: (ev) => {
            ev.stopPropagation();
            onRunNow(routine);
          },
        },
      });

  const summaryBtn = el(
    "button",
    {
      class: "routine-row-toggle",
      type: "button",
      attrs: {
        "aria-expanded": String(Boolean(isExpanded)),
        "aria-controls": "routine-detail-" + id,
      },
      on: { click: () => onToggleExpand(id, !isExpanded) },
    },
    el("span", {
      class: "routine-row-name",
      text: routine.name || "Untitled routine",
      attrs: { title: routine.name || "Untitled routine" },
    }),
    el(
      "span",
      { class: "routine-row-meta" },
      el("span", { class: "routine-row-schedule", text: scheduleWords }),
      nextRunText ? el("span", { class: "routine-row-sep", text: "·" }) : null,
      nextRunText ? el("span", { class: "routine-row-next", text: nextRunText }) : null,
      el("span", { class: "routine-row-sep", text: "·" }),
      el(
        "span",
        { class: "routine-row-outcome" },
        mark(outcomeMark),
        el("span", { text: outcome.label }),
      ),
    ),
  );

  const head = el(
    "div",
    { class: "routine-row-head" },
    summaryBtn,
    el("div", { class: "routine-row-controls" }, toggleSwitch, runActionBtn),
  );

  const card = el(
    "article",
    {
      class: "routine-card" + (routine.enabled ? "" : " is-disabled") + (isExpanded ? " is-open" : ""),
      attrs: { "data-routine-id": id },
    },
    head,
    actionError ? el("div", { class: "routine-row-error" }, notice("danger", actionError)) : null,
  );

  if (isExpanded) {
    const detail = el("div", { class: "routine-detail", id: "routine-detail-" + id });

    const agentName = resolveAgentName(routine.agent, dots);
    const metaLine = [
      "Agent: " + agentName,
      Array.isArray(routine.plugins) && routine.plugins.length
        ? "Plugins: " + routine.plugins.join(", ")
        : "",
    ]
      .filter(Boolean)
      .join(" · ");

    detail.append(
      el(
        "div",
        { class: "routine-detail-top" },
        el(
          "div",
          { class: "routine-detail-info" },
          routine.prompt ? el("p", { class: "routine-detail-prompt", text: routine.prompt }) : null,
          el("p", { class: "routine-detail-meta", text: metaLine }),
        ),
        confirmingDelete
          ? el(
              "div",
              { class: "routine-delete-confirm", attrs: { role: "alert" } },
              el("span", { class: "routine-delete-confirm-text", text: "Delete this routine?" }),
              el("button", {
                class: "btn sm danger",
                type: "button",
                disabled: Boolean(deleting),
                text: deleting ? "Deleting…" : "Delete routine",
                on: { click: () => onConfirmDelete(routine) },
              }),
              el("button", {
                class: "btn sm",
                type: "button",
                disabled: Boolean(deleting),
                text: "Cancel",
                on: { click: onCancelDelete },
              }),
            )
          : el(
              "div",
              { class: "routine-detail-actions" },
              el("button", {
                class: "btn sm",
                type: "button",
                text: "Edit",
                on: { click: () => onEdit(routine) },
              }),
              el("button", {
                class: "btn sm danger",
                type: "button",
                text: "Delete",
                on: { click: () => onRequestDelete(id) },
              }),
            ),
      ),
    );

    const historyBox = el(
      "div",
      { class: "routine-runs-section" },
      el("h2", { class: "routine-runs-heading", text: "Recent runs" }),
    );

    if (!runsState || runsState.loading) {
      historyBox.append(skeleton(2, "recent runs"));
    } else if (runsState.error) {
      historyBox.append(notice("danger", runsState.error));
    } else {
      const runs = Array.isArray(runsState.runs) ? runsState.runs : [];
      if (!runs.length) {
        historyBox.append(el("p", { class: "routine-runs-empty", text: "No runs yet." }));
      } else {
        const list = el("ul", { class: "routine-runs-list" });
        for (const run of runs.slice(0, 20)) {
          list.append(buildRunHistoryItem(run, routine.agent || "eva", onOpenInChat));
        }
        historyBox.append(list);
      }
    }

    detail.append(historyBox);
    card.append(detail);
  }

  return card;
}

export function renderRoutines(
  root,
  {
    loading,
    error,
    unavailable,
    data,
    dots = [],
    agentSettings = {},
    preferredAgent = "",
    onUseTemplate,
    pluginsData = null,
    composerOpen = false,
    promptText = "",
    draftLoading = false,
    draftError = "",
    editor = null,
    saving = false,
    saveError = "",
    saveErrorField = "",
    expandedIds = null,
    runsById = {},
    togglingIds = null,
    startingIds = null,
    stoppingIds = null,
    confirmingDeleteId = "",
    deletingId = "",
    actionErrorsById = {},
    onOpenComposer,
    onCloseComposer,
    onPromptInput,
    onUseExample,
    onContinueDraft,
    onEditorFieldChange,
    onEditorScheduleKindChange,
    onEditorTogglePlugin,
    onSaveEditor,
    onCancelEditor,
    onToggleExpand,
    onToggleEnabled,
    onRunNow,
    onStop,
    onEdit,
    onRequestDelete,
    onCancelDelete,
    onConfirmDelete,
    onOpenInChat,
    onRetry,
  },
) {
  clear(root);

  const routines = Array.isArray(data && data.routines) ? data.routines : [];
  const hasRoutines = routines.length > 0;
  const addedPlugins = addedPluginAccounts(pluginsData);

  const headActions =
    !unavailable && !editor && !draftLoading
      ? el(
          "div",
          { class: "page-head-actions" },
          el("button", {
            class: "btn primary", type: "button", id: "routine-templates-btn", text: "From template",
            on: { click: () => routineTemplates(dots,preferredAgent,onUseTemplate) },
          }),
          hasRoutines && !composerOpen && el("button", {
            class: "btn",
            type: "button",
            id: "routines-new-btn",
            text: "New routine",
            on: { click: onOpenComposer },
          }),
        )
      : null;

  const page = el(
    "div",
    { class: "view" },
    el(
      "div",
      { class: "page-head" },
      el(
        "div",
        { class: "page-head-main" },
        el("h1", { class: "title", text: "Routines", tabindex: -1 }),
        el("p", {
          class: "lede",
          text: "Ask an agent to check something on a schedule or after a run. Routines can only read. They can’t make changes or run commands.",
        }),
      ),
      headActions,
    ),
  );

  if (loading && !data && !unavailable && !error) {
    const loadPanel = panel("Loading routines");
    loadPanel.body.append(skeleton(3, "routines"));
    page.append(loadPanel.el);
    root.append(page);
    return;
  }

  if (unavailable) {
    page.append(notice("info", "Routines need a newer Eva on this computer"));
    root.append(page);
    return;
  }

  if (error) {
    const retryBtn = el("button", {
      class: "btn sm primary",
      type: "button",
      text: "Try again",
      on: { click: onRetry },
    });
    page.append(notice("danger", error, { title: "Could not load routines", actions: [retryBtn] }));
    root.append(page);
    return;
  }

  if (data && data.timezone && daemonTimezoneDiffers(data.timezone)) {
    page.append(
      el("p", {
        class: "routines-tz-note",
        text:
          "Schedules run in Eva's local time (" +
          data.timezone +
          "). Next run times below are shown in your browser's time.",
      }),
    );
  }

  if (editor) {
    page.append(
      buildRoutineEditorForm({
        editor,
        dots,
        agentSettings,
        addedPlugins,
        saving,
        saveError,
        saveErrorField,
        onFieldChange: onEditorFieldChange,
        onScheduleKindChange: onEditorScheduleKindChange,
        onTogglePlugin: onEditorTogglePlugin,
        onSubmit: onSaveEditor,
        onCancel: onCancelEditor,
      }),
    );
  } else if (!hasRoutines) {
    page.append(
      el(
        "div",
        { class: "routines-empty-head" },
        el(
          "div",
          { class: "routines-empty-copy" },
          el("p", { class: "routines-empty-title", text: "No routines yet." }),
          el("p", {
            class: "routines-empty-text",
            text: "A routine is a saved check Eva runs on a schedule to read and summarize things for you.",
          }),
        ),
        el("button", {
          class: "btn primary",
          type: "button",
          id: "routines-new-btn",
          text: "New routine",
          on: { click: onOpenComposer },
        }),
      ),
    );
    page.append(
      buildMakePromptCard({
        promptText,
        draftLoading,
        draftError,
        showCancel: false,
        onPromptInput,
        onUseExample,
        onContinue: onContinueDraft,
        onCancel: onCloseComposer,
      }),
    );
  } else if (composerOpen) {
    page.append(
      buildMakePromptCard({
        promptText,
        draftLoading,
        draftError,
        showCancel: true,
        onPromptInput,
        onUseExample,
        onContinue: onContinueDraft,
        onCancel: onCloseComposer,
      }),
    );
  }

  if (hasRoutines) {
    const list = el("div", { class: "routines-list" });
    for (const routine of routines) {
      const id = routine.id || "";
      list.append(
        buildRoutineRow({
          routine,
          dots,
          isExpanded: Boolean(expandedIds && expandedIds.has(id)),
          runsState: runsById[id] || null,
          toggling: Boolean(togglingIds && togglingIds.has(id)),
          starting: Boolean(startingIds && startingIds.has(id)),
          stopping: Boolean(stoppingIds && stoppingIds.has(id)),
          confirmingDelete: confirmingDeleteId === id,
          deleting: deletingId === id,
          actionError: actionErrorsById[id] || "",
          onToggleExpand,
          onToggleEnabled,
          onRunNow,
          onStop,
          onEdit,
          onRequestDelete,
          onCancelDelete,
          onConfirmDelete,
          onOpenInChat,
        }),
      );
    }
    page.append(list);
  }

  root.append(page);
}
