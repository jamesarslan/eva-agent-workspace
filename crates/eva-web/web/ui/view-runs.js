// Runs list view and Run detail view (timeline, live steps, result, and checks).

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
  runStateLabel,
  shortRunTitle,
} from "./dom.js";
import { chip, empty, kv, mark, notice, panel, skeleton } from "./components.js";
import { formatNonHttpTarget, renderMarkdown } from "./markdown.js";

const FILTERS = [
  { id: "all", label: "All" },
  { id: "active", label: "Active" },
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
  { loading, error, data, filter = "all", machine = "local", onFilter, onMachineChange, onRetry },
) {
  clear(root);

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
    ),
  );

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
    const failed = stage.state === "failed";
    const metaParts = [];
    if (typeof stage.seconds === "number") metaParts.push(formatDuration(stage.seconds));
    if (stage.model) metaParts.push(friendlyWorkerName(stage.model));
    const detail = stageDetailText(run, stage);

    list.append(
      el(
        "li",
        { class: "stage-item" + (failed ? " is-failed" : "") },
        el("div", { class: "stage-mark-col" }, mark(stageMarkState(stage.state))),
        el(
          "div",
          null,
          el(
            "div",
            null,
            el("span", { class: "stage-title", text: stage.title || stage.id || "Stage" }),
            el("span", { class: "stage-state", text: stageStateWords(stage.state) }),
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

function buildDetailsPanel(run) {
  const p = panel("Details");
  const tokenTotal =
    run.tokens &&
    typeof run.tokens.prompt === "number" &&
    typeof run.tokens.completion === "number"
      ? (run.tokens.prompt + run.tokens.completion).toLocaleString()
      : "";
  const costText =
    typeof run.cost_usd === "number" ? "$" + run.cost_usd.toFixed(2) : "";

  const pairs = [
    ["Repository", run.repo || ""],
    ["Started", run.started_at ? formatDateTime(run.started_at) : ""],
    ["Updated", run.updated_at ? formatDateTime(run.updated_at) : ""],
    ["Elapsed", typeof run.elapsed_s === "number" ? formatDuration(run.elapsed_s) : ""],
    ["Workflow", run.workflow || ""],
    ["Cost", costText],
    ["Tokens", tokenTotal],
  ];

  p.body.append(kv(pairs));
  return p.el;
}

export function renderRunDetail(
  root,
  { loading, error, run, taskExpanded = false, onToggleTask, onRetry },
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

  const held = isHeldBack(run);
  const stateLabel = runStateLabel(run);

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
        run.stage && run.stage.title
          ? chip("Stage: " + run.stage.title)
          : null,
      ),
    ),
  );
  page.append(head);

  if (held) {
    page.append(
      el(
        "div",
        { class: "field" },
        notice("danger", heldBackReason(run), { title: "Held back" }),
      ),
    );
  } else if (run.state === "waiting") {
    const waitingText =
      (run.needs && run.needs.summary) ||
      "This run paused and is waiting for your approval or reply.";
    page.append(
      el(
        "div",
        { class: "field" },
        notice("warn", waitingText, { title: "Waiting for you" }),
      ),
    );
  }

  if (
    (run.state === "running" || run.state === "waiting") &&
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
  const livePanel = run.live ? buildLiveStepsPanel(run) : null;
  const resultPanel = buildResultPanel(run);

  const mainCol = el(
    "div",
    { class: "stack" },
    taskPanel,
    isFinished ? resultPanel : timelinePanel,
    isFinished ? timelinePanel : livePanel,
    isFinished ? livePanel : resultPanel,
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
