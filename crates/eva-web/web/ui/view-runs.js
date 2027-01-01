// Runs list view and Run detail view (timeline, live steps, result, and checks).

import { chatHref } from "./chat-references.js";
import { DEFAULT_THREAD_ID } from "./chat-pins.js";
import { handleTemplateCommand, withTemplates } from "./template-picker.js";
import {
  clear,
  currentActivity,
  el,
  formatDateTime,
  formatDuration,
  friendlyWorkerName,
  heldBackReason,
  isHeldBack,
  needsAttention,
  runChipKind,
  runMarkState,
  runGuardReview,
  runPaused,
  runQueued,
  runStageState,
  runStateLabel,
  runWantsReply,
  shortRunTitle,
} from "./dom.js";
import {
  buildQuestionBatchCard,
  chip,
  empty,
  formatQuestionBatchAnswers,
  kv,
  mark,
  notice,
  panel,
  skeleton,
} from "./components.js";
import { formatNonHttpTarget, renderMarkdown } from "./markdown.js";

const FILTERS = [
  { id: "all", label: "All" },
  { id: "active", label: "Open" },
  { id: "attention", label: "Needs attention" },
  { id: "finished", label: "Finished" },
];

function filterRuns(runs, filterId) {
  switch (filterId) {
    case "active":
      return runs.filter((r) => r.state === "running" || r.state === "waiting");
    case "attention":
      return runs.filter(needsAttention);
    case "finished":
      return runs.filter((r) => r.state === "done" || r.state === "failed" || r.state === "stopped");
    default:
      return runs;
  }
}

// --- New run form ---

// What the person can ask the agent to do, and the workflow each choice starts.
export const RUN_MODES = [
  {
    id: "explain-loop",
    label: "Look into it and ask me first",
    hint: "The agent looks into it, writes a plan and waits for your answer before it changes anything.",
  },
  {
    id: "sdlc",
    label: "Make the change",
    hint: "The agent plans and makes the change without stopping to ask. Your project’s checks still run.",
  },
];

// The folders a run can start in, as the run route lists them.
export function runFolderChoices(route) {
  const list = route && Array.isArray(route.run_folders) ? route.run_folders : [];
  const choices = list
    .filter((f) => f && typeof f.path === "string" && f.path)
    .map((f) => {
      const name = f.name || f.path;
      const kind = f.kind === "default" || f.kind === "scratch" || f.kind === "project" ? f.kind : "listed";
      // The scratch folder is made the first time a run uses it, so it can be picked before it exists.
      const usable = f.exists !== false || kind === "scratch";
      let label = name;
      if (kind === "default") label = name + " (your main project)";
      else if (kind === "scratch") label = "No project · " + name + " (scratch folder, for one-off jobs)";
      else if (kind === "project") label = name + " (project)";
      if (!usable) label += " (not found on the server)";
      return { kind, path: f.path, name, usable, label, exists: f.exists !== false };
    });
  const scratch = choices.find((f) => f.kind === "scratch");
  if (scratch && route.allow_new_folder) {
    choices.push({ kind: "new", path: "new:", root: scratch.path, label: "Create folder…", usable: true, name: "a new folder" });
  }
  return choices;
}

// The agents a run can use now: installed, and allowed by the run route.
export function runAgentChoices(route) {
  const list = route && Array.isArray(route.profiles) ? route.profiles : [];
  const pick = route ? route.run_profile || route.default_profile || "" : "";
  return list
    .filter((p) => p && p.id && p.installed !== false && p.allowed !== false)
    .map((p) => ({
      id: p.id,
      label: (p.label || p.id) + (p.id === pick ? " (Eva’s first pick)" : ""),
      isPick: p.id === pick,
    }));
}

// Returns a sentence when the typed path would not stay inside the chosen folder, else "".
export function checkSubfolder(raw) {
  const sub = String(raw || "").trim();
  if (!sub) return "";
  if (/^[/\\~]/.test(sub) || /^[a-zA-Z]:/.test(sub)) {
    return "Give a path inside the chosen folder, without a leading / or ~.";
  }
  if (sub.split(/[/\\]/).some((part) => part === "..")) {
    return "A path with .. leaves the chosen folder, so Eva cannot use it.";
  }
  return "";
}

// The folder a run is asked to start in: the chosen folder, or the typed path inside it.
export function buildRunRepo(folder, subfolder) {
  if (!folder) return "";
  if (folder.kind === "new") return "new:" + String(subfolder || "").trim();
  const sub = String(subfolder || "")
    .trim()
    .replace(/^(\.[/\\])+/, "")
    .replace(/[/\\]+$/, "");
  if (!sub || sub === ".") return folder.kind === "scratch" ? "scratch" : folder.path;
  const sep = folder.path.includes("\\") && !folder.path.includes("/") ? "\\" : "/";
  return folder.path.replace(/[/\\]+$/, "") + sep + sub;
}

function buildNewRunPanel(newRun, { onChange, onSubmit, onCancel, onRetryLoad }) {
  const p = panel("New run", { id: "new-run-panel" });
  p.el.tabIndex = -1;
  p.el.setAttribute("aria-label", "New run");

  if (newRun.loading && !newRun.route) {
    p.body.append(skeleton(4, "the folders and agents"));
    return p.el;
  }
  if (newRun.loadError && !newRun.route) {
    p.body.append(
      notice("danger", newRun.loadError, {
        title: "Could not load the folders",
        actions: [
          el("button", { class: "btn sm primary", type: "button", text: "Try again", on: { click: onRetryLoad } }),
          el("button", { class: "btn sm", type: "button", text: "Cancel", on: { click: onCancel } }),
        ],
      }),
    );
    return p.el;
  }

  const busy = Boolean(newRun.busy);
  const folders = runFolderChoices(newRun.route);
  const usableFolders = folders.filter((f) => f.usable);
  const folder = usableFolders.find((f) => f.path === newRun.folder) || usableFolders[0] || null;
  const agents = runAgentChoices(newRun.route);
  const agent = agents.find((a) => a.id === newRun.profile) || agents.find((a) => a.isPick) || agents[0] || null;
  const mode = RUN_MODES.some((m) => m.id === newRun.mode) ? newRun.mode : RUN_MODES[0].id;
  const fieldErr = (name) => (newRun.errorField === name ? newRun.error : "");
  const invalid = (name) => (fieldErr(name) ? { "aria-invalid": "true" } : {});

  if (!folder || !agent) {
    p.body.append(
      notice(
        "warn",
        !folder
          ? "None of the folders a run may start in exists on the server. Set default_repo, or list folders under [workbench] run_folders, in eva.toml and restart Eva."
          : "No agent is installed on the server that runs may use now, so a run cannot start. Settings shows which agents Eva knows.",
        { title: "A run cannot start yet" },
      ),
      el("div", { class: "actions" }, el("button", { class: "btn", type: "button", text: "Close", id: "new-run-cancel", on: { click: onCancel } })),
    );
    return p.el;
  }

  // Where the run would start, for the folder and the typed path as they are now.
  const whereText = (chosen, sub) => {
    if (chosen.kind === "new") return buildRunRepo({ path: chosen.root }, checkSubfolder(sub) ? "" : sub);
    const repo = buildRunRepo(chosen, checkSubfolder(sub) ? "" : sub);
    return repo === "scratch" ? chosen.path : repo;
  };
  const whereNode = el("code", {
    class: "new-run-path",
    id: "new-run-where",
    text: whereText(folder, newRun.subfolder),
  });
  // Choices are kept as the person makes them; the form itself is not redrawn while it is in use,
  // only this line follows along.
  const showWhere = () => {
    const chosen = usableFolders.find((f) => f.path === folderSelect.value) || folder;
    whereNode.textContent = whereText(chosen, subInput.value);
    subLabel.textContent = chosen.kind === "new" ? "New folder name" : "Folder inside it (optional)";
    subInput.placeholder = chosen.kind === "new" ? "For example, inventory" : "for example services/api";
  };
  const folderSelect = el(
    "select",
    {
      id: "new-run-folder",
      disabled: busy,
      attrs: { "aria-describedby": "new-run-folder-hint" },
      on: {
        change: (ev) => {
          if (ev.target.value === "new:" || subInput.dataset.creating === "yes") {
            subInput.value = "";
            onChange("subfolder", "");
          }
          subInput.dataset.creating = ev.target.value === "new:" ? "yes" : "no";
          onChange("folder", ev.target.value);
          showWhere();
        },
      },
    },
    folders.map((f) =>
      el("option", { value: f.path, selected: f.path === folder.path, disabled: !f.usable, text: f.label }),
    ),
  );
  const subInput = el("input", {
    id: "new-run-subfolder",
    type: "text",
    value: newRun.subfolder || "",
    placeholder: "for example services/api",
    disabled: busy,
    attrs: {
      autocapitalize: "off",
      autocomplete: "off",
      spellcheck: "false",
      ...invalid("subfolder"),
      ...(fieldErr("subfolder") ? { "aria-describedby": "new-run-subfolder-error" } : {}),
    },
    on: {
      input: (ev) => {
        onChange("subfolder", ev.target.value);
        showWhere();
      },
    },
  });

  const subLabel = el("label", { class: "field-label", attrs: { for: "new-run-subfolder" }, text: "Folder inside it (optional)" });
  subInput.dataset.creating = folder.kind === "new" ? "yes" : "no";
  showWhere();
  const modeField = el(
    "fieldset",
    { class: "field new-run-modes" },
    el("legend", { class: "field-label", text: "What should the agent do?" }),
    RUN_MODES.map((m) =>
      el(
        "label",
        { class: "new-run-mode", attrs: { for: "new-run-mode-" + m.id } },
        el("input", {
          type: "radio",
          name: "new-run-mode",
          id: "new-run-mode-" + m.id,
          value: m.id,
          checked: m.id === mode,
          disabled: busy,
          attrs: { "aria-describedby": "new-run-mode-hint-" + m.id },
          on: { change: () => onChange("mode", m.id) },
        }),
        el(
          "span",
          { class: "new-run-mode-text" },
          el("span", { class: "new-run-mode-label", text: m.label }),
          el("span", { class: "hint", id: "new-run-mode-hint-" + m.id, text: m.hint }),
        ),
      ),
    ),
  );

  const agentSelect = el(
    "select",
    {
      id: "new-run-agent",
      disabled: busy,
      attrs: { "aria-describedby": "new-run-agent-hint" },
      on: { change: (ev) => onChange("profile", ev.target.value) },
    },
    agents.map((a) => el("option", { value: a.id, selected: a.id === agent.id, text: a.label })),
  );
  const onlyAgy = newRun.route && newRun.route.policy === "agy-only";

  const form = el(
    "form",
    {
      class: "new-run-form",
      id: "new-run-form",
      attrs: { novalidate: "" },
      on: {
        submit: (ev) => {
          ev.preventDefault();
          if (handleTemplateCommand(form.querySelector("#new-run-task"), "Runs")) return;
          onSubmit();
        },
      },
    },
    newRun.error && !newRun.errorField
      ? el("div", { class: "field", id: "new-run-error" }, notice("danger", newRun.error, { title: "The run did not start" }))
      : null,
    el(
      "div",
      { class: "field" },
      el("label", { class: "field-label", attrs: { for: "new-run-folder" }, text: "Folder on the server" }),
      folderSelect,
      el(
        "small",
        { class: "hint", id: "new-run-folder-hint" },
        "The run starts in ",
        whereNode,
        ". Eva starts runs only in these folders; more can be listed under [workbench] run_folders in eva.toml, or added as projects.",
      ),
    ),
    el(
      "div",
      { class: "field" },
      subLabel,
      subInput,
      fieldErr("subfolder")
        ? el("small", { class: "field-error", id: "new-run-subfolder-error", text: fieldErr("subfolder") })
        : null,
    ),
    el(
      "div",
      { class: "field" },
      el("label", { class: "field-label", attrs: { for: "new-run-task" }, text: "Task" }),
      withTemplates(el("textarea", {
        id: "new-run-task",
        rows: 4,
        value: newRun.task || "",
        placeholder: "Say what you want done, for example: find out why the login test fails",
        disabled: busy,
        attrs: {
          required: "",
          ...invalid("task"),
          ...(fieldErr("task") ? { "aria-describedby": "new-run-task-error" } : {}),
        },
        on: { input: (ev) => onChange("task", ev.target.value) },
      }), "Runs"),
      fieldErr("task") ? el("small", { class: "field-error", id: "new-run-task-error", text: fieldErr("task") }) : null,
    ),
    modeField,
    el(
      "div",
      { class: "field" },
      el("label", { class: "field-label", attrs: { for: "new-run-agent" }, text: "Agent" }),
      agentSelect,
      el("small", {
        class: "hint",
        id: "new-run-agent-hint",
        text: onlyAgy
          ? "Runs are set to Antigravity only, so every run uses it. Settings changes that."
          : "The agent that does the work. Eva’s first pick is chosen for you; Settings changes it.",
      }),
    ),
    el(
      "div",
      { class: "actions" },
      el("button", {
        class: "btn primary",
        type: "submit",
        id: "new-run-start",
        disabled: busy,
        text: busy ? "Starting…" : "Start run",
      }),
      el("button", { class: "btn", type: "button", id: "new-run-cancel", disabled: busy, text: "Cancel", on: { click: onCancel } }),
    ),
  );

  p.body.append(form);
  return p.el;
}

function buildRunListRow(run) {
  const label = runStateLabel(run);
  const activity = currentActivity(run);
  const timeText = formatDateTime(run.updated_at || run.finished_at || run.started_at);
  const held = isHeldBack(run);

  return el(
    "a",
    { class: "row run-row", href: "#/runs/" + encodeURIComponent(run.id) },
    mark(runMarkState(run)),
    el(
      "div",
      { class: "row-main run-row-main" },
      el("span", { class: "row-title run-row-title", text: shortRunTitle(run.title) }),
      el(
        "div",
        { class: "run-row-meta" },
        run.machine ? chip(run.machine, "accent") : null,
        run.repo ? el("span", { class: "run-repo", text: run.repo }) : null,
        timeText ? el("span", { class: "run-time", text: timeText }) : null,
        activity
          ? el("span", {
              class: (held ? "run-reason" : "run-activity") + " run-activity-desktop",
              text: activity,
            })
          : null,
      ),
    ),
    el("div", { class: "row-end run-row-state" }, chip(label, runChipKind(run))),
  );
}

export function renderRunsList(
  root,
  {
    loading,
    error,
    data,
    filter = "all",
    machine = "local",
    onFilter,
    onMachineChange,
    onRetry,
    // The "New run" form: null when this Eva cannot start runs from the browser.
    newRun = null,
    onOpenNewRun,
    onCloseNewRun,
    onNewRunChange,
    onStartRun,
    onRetryNewRun,
  },
) {
  clear(root);

  const formOpen = Boolean(newRun && newRun.open);
  const headActions =
    newRun && !formOpen
      ? el(
          "div",
          { class: "page-head-actions" },
          el("button", {
            class: "btn primary",
            type: "button",
            id: "new-run-open",
            text: "New run",
            on: { click: onOpenNewRun },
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
        el("h1", { class: "title", text: "Runs", tabindex: -1 }),
        el("p", {
          class: "lede",
          text: "What your agents are working on, waiting for, or finished.",
        }),
      ),
      headActions,
    ),
  );

  page.append(el("a", { class: "watch-entry", href: "#/watch-factory", text: "Watch factory  ·  See agents at work  →" }));
  if (newRun && newRun.notice && !formOpen) {
    page.append(el("div", { class: "field", id: "new-run-notice" }, notice("ok", newRun.notice, { title: "Run started" })));
  }
  if (formOpen) {
    page.append(
      buildNewRunPanel(newRun, {
        onChange: onNewRunChange,
        onSubmit: onStartRun,
        onCancel: onCloseNewRun,
        onRetryLoad: onRetryNewRun,
      }),
    );
  }

  if (loading && !data) {
    const loadPanel = panel("Loading runs");
    loadPanel.body.append(skeleton(5, "runs"));
    page.append(loadPanel.el);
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
    page.append(notice("danger", error, { title: "Could not load runs", actions: [retryBtn] }));
    root.append(page);
    return;
  }

  if (data && data.available === false) {
    page.append(
      notice("warn", data.error || "Workbench could not list runs right now.", {
        title: "Runs are unavailable",
      }),
    );
    root.append(page);
    return;
  }

  const machines = data && Array.isArray(data.machines) ? data.machines : [];
  if (machines.length > 0) {
    const machineSeg = el("div", {
      class: "segmented machine-switcher",
      attrs: { role: "group", "aria-label": "Choose machine" },
    });
    const choices = [
      { id: "local", label: "This computer" },
      ...machines.map((m) => ({ id: m, label: m })),
      { id: "all", label: "All machines" },
    ];
    for (const item of choices) {
      machineSeg.append(
        el("button", {
          class: "seg-btn",
          type: "button",
          text: item.label,
          attrs: { "aria-pressed": String(machine === item.id) },
          on: { click: () => onMachineChange && onMachineChange(item.id) },
        }),
      );
    }
    page.append(el("div", { class: "filter-bar" }, machineSeg));
  }

  const warnings = data && Array.isArray(data.warnings) ? data.warnings : [];
  if (warnings.length > 0) {
    const msg = warnings.map((w) => (w.machine ? w.machine + ": " : "") + (w.error || "unreachable")).join(" · ");
    page.append(notice("warn", msg, { title: "Remote machine offline" }));
  }

  const allRuns = Array.isArray(data && data.runs) ? data.runs : [];
  const visibleRuns = filterRuns(allRuns, filter);

  const seg = el("div", { class: "segmented", attrs: { role: "group", "aria-label": "Filter runs" } });
  for (const item of FILTERS) {
    const count = filterRuns(allRuns, item.id).length;
    seg.append(
      el(
        "button",
        {
          class: "seg-btn",
          type: "button",
          attrs: { "aria-pressed": String(filter === item.id) },
          on: { click: () => onFilter(item.id) },
        },
        el("span", { text: item.label }),
        el("span", { class: "seg-count", text: String(count) }),
      ),
    );
  }
  page.append(el("div", { class: "filter-bar" }, seg));

  const listPanel = panel("Runs", { count: visibleRuns.length });
  if (visibleRuns.length) {
    listPanel.body.append(el("div", { class: "rows" }, visibleRuns.map(buildRunListRow)));
  } else {
    const msg =
      allRuns.length === 0
        ? "No runs recorded yet"
        : "No runs match this filter";
    listPanel.body.append(empty(msg));
  }
  page.append(listPanel.el);

  root.append(page);
}

function stageMarkState(stageState) {
  switch (stageState) {
    case "done":
      return "ok";
    case "running":
      return "busy";
    case "waiting":
      return "warn";
    case "failed":
      return "down";
    default:
      return "idle";
  }
}

function stageStateWords(stageState) {
  switch (stageState) {
    case "queued":
      return "Queued";
    case "paused":
      return "Paused";
    case "done":
      return "Done";
    case "running":
      return "In progress";
    case "waiting":
      return "Waiting for you";
    case "failed":
      return "Stopped here";
    case "skipped":
      return "Skipped";
    case "pending":
      return "Upcoming";
    default:
      return stageState || "";
  }
}

function verificationChipKind(verification) {
  if (!verification) return "";
  switch (verification.state) {
    case "verified":
      return "ok";
    case "failed":
      return "danger";
    case "unverified":
      return "warn";
    default:
      return "";
  }
}

function safeHttpHref(rawUrl) {
  if (typeof rawUrl !== "string") return "";
  const trimmed = rawUrl.trim();
  if (!trimmed) return "";
  try {
    const parsed = new URL(trimmed);
    if (parsed.protocol === "https:" || parsed.protocol === "http:") return parsed.href;
  } catch (_err) {
    return "";
  }
  return "";
}

function stageDetailText(run, stage) {
  if (!stage || !stage.detail) return "";
  const detail = String(stage.detail).trim();
  if (isHeldBack(run) && stage.state === "failed") {
    const cleaned = detail.replace(/^held back by safety checks:\s*/i, "").trim();
    if (!cleaned) return "";
    return cleaned.charAt(0).toUpperCase() + cleaned.slice(1);
  }
  return detail;
}

function buildTimelinePanel(run) {
  const stages = Array.isArray(run.timeline) ? run.timeline : [];
  const p = panel("Stages", { count: stages.length || undefined });
  if (!stages.length) {
    p.body.append(empty("No stage timeline available yet"));
    return p.el;
  }

  const list = el("ol", { class: "timeline" });
  for (const stage of stages) {
    const state = runStageState(run, stage.state);
    const failed = stage.state === "failed";
    const metaParts = [];
    if (typeof stage.seconds === "number") metaParts.push(formatDuration(stage.seconds));
    if (stage.model) metaParts.push(friendlyWorkerName(stage.model));
    const detail = state === stage.state ? stageDetailText(run, stage) : "";

    list.append(
      el(
        "li",
        { class: "stage-item" + (failed ? " is-failed" : "") },
        el("div", { class: "stage-mark-col" }, mark(stageMarkState(state))),
        el(
          "div",
          null,
          el(
            "div",
            null,
            el("span", { class: "stage-title", text: stage.title || stage.id || "Stage" }),
            el("span", { class: "stage-state", text: stageStateWords(state) }),
          ),
          detail ? el("div", { class: "stage-detail", text: detail }) : null,
        ),
        metaParts.length ? el("div", { class: "stage-meta", text: metaParts.join(" · ") }) : null,
      ),
    );
  }
  p.body.append(list);
  return p.el;
}

function buildLiveStepsPanel(run) {
  const live = run.live;
  const recent = live && Array.isArray(live.recent) ? live.recent : [];
  const p = panel("Live steps", { count: recent.length || undefined });

  if (!live) {
    p.body.append(empty("Not actively streaming steps"));
    return p.el;
  }

  const metaParts = [];
  if (live.model) metaParts.push(friendlyWorkerName(live.model));
  if (typeof live.turn === "number") metaParts.push("Turn " + live.turn);
  if (typeof live.stage_elapsed_s === "number") metaParts.push(formatDuration(live.stage_elapsed_s));

  p.body.append(
    el(
      "div",
      { class: "live-current" },
      mark(live.stalled ? "warn" : "busy"),
      el(
        "div",
        { class: "row-main" },
        el("div", { class: "row-title", text: live.line || "Working" }),
        metaParts.length ? el("div", { class: "row-meta", text: metaParts.join(" · ") }) : null,
      ),
    ),
  );

  if (recent.length) {
    const list = el("ul", { class: "steps-list" });
    for (const step of recent) {
      list.append(
        el(
          "li",
          { class: "step-item" },
          el("span", { class: "step-line", text: step.line || "" }),
          step.at ? el("span", { class: "step-time", text: formatDateTime(step.at) }) : null,
        ),
      );
    }
    p.body.append(list);
  } else {
    p.body.append(el("p", { class: "muted", text: "No earlier steps recorded yet." }));
  }

  return p.el;
}

function isLongTaskText(rawTask) {
  if (!rawTask) return false;
  const lines = rawTask.split(/\r?\n/);
  return lines.length > 6 || rawTask.length > 360;
}

function buildTaskPanel(run, { expanded = false, onToggleExpand } = {}) {
  const rawTask =
    (run.task && typeof run.task.text === "string" && run.task.text.trim()) ||
    (typeof run.title === "string" ? run.title.trim() : "");
  if (!rawTask) return null;

  const canClamp = isLongTaskText(rawTask);
  const p = panel("Task");
  p.body.append(
    el("div", {
      class: "task-body" + (canClamp && !expanded ? " is-clamped" : ""),
      text: rawTask,
    }),
  );
  if (canClamp && onToggleExpand) {
    p.body.append(
      el("button", {
        class: "btn link task-toggle",
        type: "button",
        text: expanded ? "Show less" : "Show all",
        attrs: { "aria-expanded": String(Boolean(expanded)) },
        on: { click: () => onToggleExpand() },
      }),
    );
  }
  if (run.task && run.task.truncated) {
    p.body.append(el("p", { class: "hint", text: "Task text was shortened for display." }));
  }
  return p.el;
}

function buildResultPanel(run) {
  const p = panel("Result");
  const result = run.result;
  if (!result || !result.summary) {
    p.body.append(
      empty(
        run.state === "running" || run.state === "waiting"
          ? "No result yet"
          : "No result summary recorded",
      ),
    );
    return p.el;
  }

  const body = el("div", { class: "result-body md-body" });
  body.append(renderMarkdown(result.summary));
  p.body.append(body);

  if (result.truncated) {
    p.body.append(el("p", { class: "hint", text: "Result text was shortened for display." }));
  }

  const links = Array.isArray(result.links) ? result.links : [];
  if (result.receipt_path || links.length) {
    const extra = el("div", { class: "result-links" });
    if (result.receipt_path) {
      const receiptTarget = formatNonHttpTarget(result.receipt_path);
      extra.append(
        el(
          "div",
          { class: "muted" },
          "Receipt: ",
          receiptTarget
            ? el("code", {
                class: "md-code-inline",
                title: receiptTarget.fullPath,
                text: receiptTarget.fileName,
              })
            : result.receipt_path,
        ),
      );
    }
    for (const item of links) {
      const rawUrl = typeof item === "string" ? item : item && item.url;
      const label =
        typeof item === "string"
          ? item
          : item && (item.title || item.label || item.url);
      const url = safeHttpHref(rawUrl);
      if (url) {
        extra.append(
          el("a", {
            class: "link",
            href: url,
            text: label || url,
            attrs: { rel: "noopener noreferrer", target: "_blank" },
          }),
        );
      } else {
        const nonHttp = formatNonHttpTarget(rawUrl);
        if (nonHttp) {
          extra.append(
            el("code", {
              class: "md-code-inline",
              title: nonHttp.fullPath,
              text: nonHttp.fileName,
            }),
          );
        } else if (label) {
          extra.append(el("span", { class: "muted", text: label }));
        }
      }
    }
    p.body.append(extra);
  }

  return p.el;
}

function plainVerdict(verdict, sendAllowed) {
  const raw = String(verdict || "").trim().toLowerCase();
  switch (raw) {
    case "hold":
      return "Held for review";
    case "block":
      return "Blocked";
    case "pass":
    case "allow":
      return "Passed";
    case "fail":
      return "Did not pass";
    case "warn":
      return "Needs review";
    default:
      return sendAllowed === false ? "Held for review" : "Checked";
  }
}

function plainRiskLevel(score) {
  if (typeof score !== "number" || !Number.isFinite(score)) return "";
  if (score >= 70) return "High";
  if (score >= 35) return "Medium";
  return "Low";
}

function buildChecksPanel(run) {
  const evidence = Array.isArray(run.evidence) ? run.evidence : [];
  const held = isHeldBack(run);
  const p = panel("Checks", { count: evidence.length || undefined });
  const stack = el("div", { class: "stacked-list" });

  // When a run is held back and has evidence checks, the top notice already states why it was held;
  // omit the repetitive verification card so the held-back reason is not shown three times.
  if (run.verification && !(held && evidence.length > 0)) {
    const v = run.verification;
    stack.append(
      el(
        "div",
        { class: "stacked-item" },
        el(
          "div",
          { class: "stacked-item-head" },
          el("strong", { text: "Run verification" }),
          chip(v.label || "Not verified", verificationChipKind(v)),
        ),
        !held && v.detail ? el("p", { class: "muted", text: v.detail }) : null,
      ),
    );
  }

  for (const check of evidence) {
    const rawVerdict = String(check.verdict || "").trim().toLowerCase();
    const verdictLabel = plainVerdict(check.verdict, check.send_allowed);
    const kind =
      check.send_allowed === false || rawVerdict === "block" || rawVerdict === "fail"
        ? "danger"
        : rawVerdict === "pass" || rawVerdict === "allow"
          ? "ok"
          : "warn";

    const pairs = [
      ["What it found", check.summary || ""],
      [
        "How sure the check is",
        typeof check.evidence_pct === "number" ? check.evidence_pct + "%" : "",
      ],
      ["Risk level", plainRiskLevel(check.risk)],
      [
        "What it flagged",
        !held && Array.isArray(check.hazards) && check.hazards.length
          ? check.hazards.join("; ")
          : "",
      ],
      ["Checked", check.at ? formatDateTime(check.at) : ""],
    ];

    stack.append(
      el(
        "div",
        { class: "stacked-item" },
        el(
          "div",
          { class: "stacked-item-head" },
          el("strong", { text: check.title || "Safety check" }),
          chip(verdictLabel, kind),
        ),
        kv(pairs),
      ),
    );
  }

  if (!stack.childElementCount) {
    p.body.append(empty("No checks recorded for this run"));
  } else {
    p.body.append(stack);
  }

  return p.el;
}

// --- Reply to a run that waits ---

// What a waiting run wrote for its owner: the plan, and any questions it has.
function buildPlanPanel(run) {
  const plan = run.plan;
  if (!runWantsReply(run) || !plan || typeof plan.text !== "string" || !plan.text.trim()) return null;
  const p = panel("Plan and questions", { id: "run-plan-panel" });
  const body = el("div", { class: "result-body md-body" });
  body.append(renderMarkdown(plan.text));
  p.body.append(body);
  if (plan.truncated) {
    p.body.append(el("p", { class: "hint", text: "This text was shortened for display." }));
  }
  return p.el;
}

// True while a reply that was just sent has not shown up in the run yet (at most a minute).
export function replyStillOnItsWay(run, reply, now = Date.now()) {
  return Boolean(
    reply &&
      run &&
      reply.sentRunId === run.id &&
      run.state === "waiting" &&
      (run.updated_at || "") === (reply.sentUpdatedAt || "") &&
      now - (reply.sentAt || 0) < 60000,
  );
}

function buildReplyPanel(run, reply, { onInput, onSend, onAskExecute, onCancelExecute, onCheck }) {
  const p = panel("Your reply", { id: "run-reply-panel" });
  const busy = Boolean(reply.busy);
  const checkFirst = reply.receipt === "missing";
  const textErr = reply.errorField === "text" ? reply.error : "";

  const form = el(
    "form",
    {
      class: "run-reply-form",
      id: "run-reply-form",
      attrs: { novalidate: "" },
      on: {
        submit: (ev) => {
          ev.preventDefault();
          if (!reply.confirming) onSend(false);
        },
      },
    },
    reply.changed
      ? el("div", { class: "field", id: "run-reply-note" }, notice("warn", "The request changed. Check the new question and your saved draft before replying."))
      : null,
    reply.error && !textErr
      ? el("div", { class: "field", id: "run-reply-error" },
          reply.receipt
            ? notice("warn", reply.error, {
                title: "Check before resending",
                actions: checkFirst
                  ? [el("button", { class: "btn sm", type: "button", id: "run-reply-check", text: "Check run", on: { click: onCheck } })]
                  : null,
              })
            : notice("danger", reply.error, { title: "Your reply was not sent" }))
      : null,
    el(
      "div",
      { class: "field" },
      el("label", {
        class: "field-label",
        attrs: { for: "run-reply-text" },
        text: "Answer the run’s questions, or say what should change",
      }),
      el("textarea", {
        id: "run-reply-text",
        rows: 4,
        value: reply.text || "",
        disabled: busy || checkFirst,
        attrs: {
          "aria-describedby": textErr ? "run-reply-text-error run-reply-hint" : "run-reply-hint",
          ...(textErr ? { "aria-invalid": "true" } : {}),
        },
        on: { input: (ev) => onInput(ev.target.value) },
      }),
      textErr ? el("small", { class: "field-error", id: "run-reply-text-error", text: textErr }) : null,
      el("small", {
        class: "hint",
        id: "run-reply-hint",
        text: "Reply sends feedback. A plan review asks for a revision. Other runs may continue work. Reply and do it asks the agent to make the changes.",
      }),
    ),
  );

  if (reply.confirming) {
    form.append(
      el(
        "div",
        { class: "run-reply-confirm", id: "run-reply-confirm-box", attrs: { role: "group", "aria-labelledby": "run-reply-confirm-text" } },
        el("p", {
          class: "run-reply-confirm-text",
          id: "run-reply-confirm-text",
          text: "Ask the agent to make the changes using this reply?",
        }),
        el(
          "div",
          { class: "actions" },
          el("button", {
            class: "btn primary",
            type: "button",
            id: "run-reply-confirm",
            disabled: busy,
            text: busy ? "Sending…" : "Yes, do it",
            on: { click: () => onSend(true) },
          }),
          el("button", {
            class: "btn",
            type: "button",
            id: "run-reply-cancel",
            disabled: busy,
            text: "Cancel",
            on: { click: onCancelExecute },
          }),
        ),
      ),
    );
  } else {
    form.append(
      el(
        "div",
        { class: "actions" },
        el("button", {
          class: "btn primary",
          type: "submit",
          id: "run-reply-send",
          disabled: busy || checkFirst,
          text: busy ? "Sending…" : "Reply",
        }),
        el("button", {
          class: "btn",
          type: "button",
          id: "run-reply-do",
          disabled: busy || checkFirst,
          text: "Reply and do it",
          on: { click: onAskExecute },
        }),
      ),
    );
  }

  p.body.append(form);
  return p.el;
}

// Workbench also stores zero when a harness omits usage or has no known price.
function runCostText(usd) {
  if (!Number.isFinite(usd) || usd <= 0) return "Unavailable";
  return (usd < 0.01 ? "Under $0.01" : "$" + usd.toFixed(2)) + " (estimate)";
}

function runTokenText(tokens) {
  const count = (n) => Number.isSafeInteger(n) && n > 0 ? n : 0;
  const input = count(tokens?.prompt);
  const output = count(tokens?.completion);
  if (!Number.isSafeInteger(input + output)) return "Unavailable";
  if (input && output) return (input + output).toLocaleString();
  if (input) return input.toLocaleString() + " input · output unavailable";
  if (output) return output.toLocaleString() + " output · input unavailable";
  return "Unavailable";
}

function buildDetailsPanel(run) {
  const p = panel("Details");
  const pairs = [
    ["Repository", run.repo || ""],
    ["Started", run.started_at ? formatDateTime(run.started_at) : ""],
    ["Updated", run.updated_at ? formatDateTime(run.updated_at) : ""],
    ["Elapsed", typeof run.elapsed_s === "number" ? formatDuration(run.elapsed_s) : ""],
    ["Workflow", run.workflow || ""],
    ["Cost", runCostText(run.cost_usd)],
    ["Tokens", runTokenText(run.tokens)],
  ];

  p.body.append(
    kv(pairs),
    el("p", {
      class: "hint",
      text: "Counts may be estimates. Check your provider for charges and plan coverage.",
    }),
  );
  return p.el;
}

function runQuestionBatches(run) {
  if (!run || typeof run !== "object") return [];
  const raw = run.questions || (run.plan && run.plan.questions) || null;
  if (!raw) return [];
  if (Array.isArray(raw)) {
    // Support either an array of QuestionBatch objects or a flat array of QuestionItem objects.
    if (raw.length && raw[0] && Array.isArray(raw[0].questions)) {
      return raw.filter((b) => b && Array.isArray(b.questions) && b.questions.length);
    }
    const items = raw.filter((q) => q && (q.prompt || q.id));
    if (items.length) {
      return [
        {
          id: "run-questions-" + (run.id || "batch"),
          title: "Clarifying questions",
          questions: items,
          _embedded: true,
        },
      ];
    }
    return [];
  }
  if (typeof raw === "object" && Array.isArray(raw.questions) && raw.questions.length) {
    return [raw];
  }
  return [];
}

function buildRunQuestionsPanel(
  run,
  {
    questionDrafts = {},
    submittingQuestionId = "",
    questionErrors = {},
    onChangeQuestionDraft = null,
    onSubmitRunQuestions = null,
    onReplyInput = null,
    onReply = null,
  } = {},
) {
  if (!runWantsReply(run) || run.machine) return null;
  const batches = runQuestionBatches(run);
  if (!batches.length) return null;
  const p = panel("Clarifying questions", { id: "run-questions-panel" });
  const stack = el("div", { class: "stack" });
  for (const batch of batches) {
    const card = buildQuestionBatchCard(batch, {
      draft: questionDrafts[batch.id] || null,
      submitting: submittingQuestionId === batch.id,
      error: questionErrors[batch.id] || "",
      onChangeDraft: onChangeQuestionDraft,
      onSubmit: (batchId, payload) => {
        if (!batch._embedded && onSubmitRunQuestions) {
          onSubmitRunQuestions(batchId, payload);
          return;
        }
        const summary = formatQuestionBatchAnswers(batch, payload);
        if (onReplyInput) onReplyInput(summary);
        if (onReply && !payload.cancelled) onReply(false);
      },
    });
    if (card) stack.append(card);
  }
  if (!stack.childElementCount) return null;
  p.body.append(stack);
  return p.el;
}

export function renderRunDetail(
  root,
  {
    loading,
    error,
    run,
    taskExpanded = false,
    onToggleTask,
    onRetry,
    // The reply box of a waiting run: null when this Eva cannot take replies from the browser.
    reply = null,
    onReplyInput,
    onReply,
    onAskReplyExecute,
    onCancelReplyExecute,
    questionDrafts = {},
    submittingQuestionId = "",
    questionErrors = {},
    onChangeQuestionDraft = null,
    onSubmitRunQuestions = null,
  },
) {
  clear(root);

  const page = el(
    "div",
    { class: "view" },
    el("a", { class: "link back-link", href: "#/runs", text: "‹ Back to Runs" }),
  );

  if (loading && !run) {
    page.append(el("h1", { class: "title", text: "Loading run", tabindex: -1 }));
    const loadPanel = panel("Loading");
    loadPanel.body.append(skeleton(5, "run details"));
    page.append(loadPanel.el);
    root.append(page);
    return;
  }

  if (error) {
    page.append(el("h1", { class: "title", text: "Run", tabindex: -1 }));
    const retryBtn = el("button", {
      class: "btn sm primary",
      type: "button",
      text: "Try again",
      on: { click: onRetry },
    });
    page.append(notice("danger", error, { title: "Could not load run", actions: [retryBtn] }));
    root.append(page);
    return;
  }

  if (!run) {
    page.append(el("h1", { class: "title", text: "Run", tabindex: -1 }));
    page.append(empty("Run not found"));
    root.append(page);
    return;
  }

  if (run.chat?.dot_id && typeof run.chat.thread_id === "string") {
    page.append(el("a", { class: "link back-link", id: "run-chat",
      href: chatHref(run.chat.dot_id, run.chat.thread_id || DEFAULT_THREAD_ID), text: "Back to chat" }));
  }
  const held = isHeldBack(run);
  const stateLabel = runStateLabel(run);
  const stoppedProgress = runPaused(run) || runQueued(run);

  const head = el(
    "div",
    { class: "page-head" },
    el(
      "div",
      { class: "page-head-main" },
      el("h1", { class: "title", text: shortRunTitle(run.title), tabindex: -1 }),
      el(
        "div",
        { class: "detail-chips" },
        chip(stateLabel, runChipKind(run)),
        run.verification && run.verification.label
          ? chip(run.verification.label, verificationChipKind(run.verification))
          : null,
        !stoppedProgress && run.stage && run.stage.title
          ? chip("Stage: " + run.stage.title)
          : null,
      ),
    ),
  );
  page.append(head);

  // A run on another machine is answered there; this box talks to the Workbench on this computer.
  const canReply = Boolean(reply) && runWantsReply(run) && !run.machine;
  const replySent = Boolean(reply) && reply.sentRunId === run.id && (run.state !== "waiting" || replyStillOnItsWay(run, reply));
  const showReplyBox = canReply && !replySent;

  if (stoppedProgress || runGuardReview(run)) {
    page.append(el("div", { class: "field" }, notice(runQueued(run) ? "info" : "warn", currentActivity(run))));
  } else if (replySent && Date.now() - (reply.sentAt || 0) < 60000) {
    page.append(
      el(
        "div",
        { class: "field", id: "run-reply-sent" },
        notice(
          "ok",
          reply.sentExecute
            ? "The agent was asked to make the changes. Check progress here."
            : "The agent will use your reply within its current instructions. Check progress here.",
          { title: "Reply sent" },
        ),
      ),
    );
  } else if (held) {
    page.append(
      el(
        "div",
        { class: "field" },
        notice("danger", heldBackReason(run), { title: "Held back" }),
      ),
    );
  } else if (run.state === "waiting") {
    const waitingText = currentActivity(run);
    const jump = showReplyBox
      ? [
          el("button", {
            class: "btn sm",
            type: "button",
            id: "run-reply-jump",
            text: "Write a reply",
            on: {
              click: () => {
                const box = document.getElementById("run-reply-text");
                if (box) {
                  box.scrollIntoView({ block: "center" });
                  box.focus({ preventScroll: true });
                }
              },
            },
          }),
        ]
      : null;
    page.append(
      el(
        "div",
        { class: "field" },
        notice("warn", waitingText, { title: stateLabel, actions: jump }),
      ),
    );
  }

  if (
    !stoppedProgress && (run.state === "running" || run.state === "waiting") &&
    typeof run.progress_pct === "number"
  ) {
    const pct = Math.max(0, Math.min(100, Math.round(run.progress_pct)));
    const barPanel = panel("Progress");
    barPanel.body.append(
      el(
        "div",
        { class: "detail-progress" },
        el(
          "div",
          { class: "detail-progress-meta" },
          el("span", { text: currentActivity(run) || stateLabel }),
          el("span", { text: pct + "%" }),
        ),
        el("progress", { attrs: { value: String(pct), max: "100", "aria-label": "Run progress" } }),
      ),
    );
    page.append(barPanel.el);
  }

  const isFinished =
    run.state === "done" || run.state === "failed" || run.state === "stopped";
  const taskPanel = buildTaskPanel(run, {
    expanded: taskExpanded,
    onToggleExpand: onToggleTask,
  });
  const timelinePanel = buildTimelinePanel(run);
  const livePanel = run.live && !stoppedProgress ? buildLiveStepsPanel(run) : null;
  const resultPanel = buildResultPanel(run);

  const replyPanel = showReplyBox
    ? buildReplyPanel(run, reply, {
        onCheck: onRetry,
        onInput: onReplyInput,
        onSend: onReply,
        onAskExecute: onAskReplyExecute,
        onCancelExecute: onCancelReplyExecute,
      })
    : null;

  // A waiting run has no result yet; what it wrote for its owner stands in that place, with the
  // reply box right under it.
  const planPanel = buildPlanPanel(run);
  const questionsPanel = showReplyBox && reply.receipt !== "missing" && !reply.busy ? buildRunQuestionsPanel(run, {
    questionDrafts,
    submittingQuestionId,
    questionErrors,
    onChangeQuestionDraft,
    onSubmitRunQuestions,
    onReplyInput,
    onReply,
  }) : null;

  const mainCol = el(
    "div",
    { class: "stack" },
    taskPanel,
    isFinished ? resultPanel : timelinePanel,
    isFinished ? timelinePanel : livePanel,
    isFinished ? livePanel : planPanel || resultPanel,
    questionsPanel,
    replyPanel,
  );

  const sideCol = el(
    "div",
    { class: "stack" },
    buildChecksPanel(run),
    buildDetailsPanel(run),
  );

  page.append(el("div", { class: "cols" }, mainCol, sideCol));
  root.append(page);
}
