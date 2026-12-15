// Packs view: "What do you want to use Eva for?" — browse packs, inspect hardware-aware plans, set up with live progress, and remove safely.

import { clear, el, formatDownloadSize, formatDuration, formatSize } from "./dom.js";
import { chip, empty, mark, notice, panel, skeleton } from "./components.js";

export { formatDownloadSize, formatSize as formatPlainBytes };

function isSizeNeedPhrase(phrase) {
  const text = String(phrase || "").trim();
  if (!text) return false;
  if (!/\b\d+(?:[.,]\d+)?\s*(?:kb|mb|gb|tb|kib|mib|gib|tib)\b/i.test(text)) {
    return false;
  }
  if (/\b(?:vram|ram|memory|graphics|gpu)\b/i.test(text)) {
    return false;
  }
  return true;
}

function cleanNeedPhrase(phrase) {
  return String(phrase || "").trim().replace(/\.+$/, "");
}

function firstSentence(text) {
  const clean = String(text || "").trim();
  if (!clean) return "";
  const match = clean.match(/^.+?[.!?](?:\s|$)/);
  return match ? match[0].trim() : clean;
}

function packStatusInfo(status) {
  const st = status && typeof status === "object" ? status : { state: "not_set_up" };
  switch (st.state) {
    case "ready":
      return { label: "Ready", chipKind: "ok", markState: "ok", missing: [] };
    case "partly_set_up":
      return {
        label: "Partly set up",
        chipKind: "warn",
        markState: "warn",
        missing: Array.isArray(st.missing) ? st.missing.filter(Boolean) : [],
      };
    default:
      return { label: "Not set up", chipKind: "", markState: "idle", missing: [] };
  }
}

function formatTimeLeft(job) {
  if (!job || typeof job !== "object") return "";
  if (typeof job.time_left === "string" && job.time_left.trim()) {
    return job.time_left.trim();
  }
  const secs =
    typeof job.seconds_left === "number"
      ? job.seconds_left
      : typeof job.eta_seconds === "number"
      ? job.eta_seconds
      : typeof job.remaining_seconds === "number"
        ? job.remaining_seconds
        : null;
  if (typeof secs === "number" && Number.isFinite(secs) && secs > 0) {
    return formatDuration(secs) + " left";
  }
  return "";
}

function buildActiveJobPanel({ job, stopping, error, onStop, onDismiss }) {
  if (!job) return null;
  const state = String(job.state || "running").toLowerCase();
  const isActive = state === "waiting" || state === "running";
  const isDone = state === "done";
  const isStopped = state === "stopped";
  const isFailed = state === "failed";

  const title = "Setting up " + (job.pack_name || job.pack_id || "pack");
  const statusChip = isDone
    ? chip("Ready", "ok")
    : isStopped
      ? chip("Stopped", "warn")
      : isFailed
        ? chip("Failed", "danger")
        : chip(job.cancel_requested ? "Stopping…" : "Setting up", "accent");

  const doneBytes = typeof job.overall_done_bytes === "number" ? job.overall_done_bytes : 0;
  const totalBytes = typeof job.overall_total_bytes === "number" ? job.overall_total_bytes : 0;
  const hasKnownTotal = totalBytes > 0;

  const stepLine =
    (typeof job.current_step === "string" && job.current_step.trim()) ||
    (typeof job.message === "string" && job.message.trim()) ||
    (isDone
      ? "Setup finished."
      : isStopped
        ? "Setup stopped. You can continue it later."
        : isFailed
          ? "Setup could not finish."
          : "Preparing setup…");

  const stepCounter =
    typeof job.step_index === "number" && typeof job.step_count === "number" && job.step_count > 0
      ? "Step " + Math.min(job.step_index, job.step_count) + " of " + job.step_count
      : "";

  const progressText =
    typeof job.progress_text === "string" && job.progress_text.trim()
      ? job.progress_text.trim()
      : hasKnownTotal
        ? formatSize(Math.min(doneBytes, totalBytes)) + " of " + formatSize(totalBytes)
        : "";
  const timeLeft = isActive ? formatTimeLeft(job) : "";

  const metaParts = [stepCounter, progressText, timeLeft].filter(Boolean);

  const progressBar = isActive
    ? hasKnownTotal
      ? el("progress", {
          class: "pack-progress-bar",
          attrs: {
            max: String(totalBytes),
            value: String(Math.min(doneBytes, totalBytes)),
            "aria-label": title + " progress",
          },
        })
      : el("progress", {
          class: "pack-progress-bar is-indeterminate",
          attrs: {
            "aria-label": title + " progress",
          },
        })
    : null;

  const box = el(
    "section",
    {
      class: "panel pack-job-panel",
      id: "pack-active-job",
      attrs: { "aria-live": "polite", "aria-label": title },
    },
    el(
      "div",
      { class: "panel-head" },
      el("h2", { class: "panel-title", text: title }),
      el("div", { class: "panel-actions" }, statusChip),
    ),
    el(
      "div",
      { class: "panel-body pack-job-body" },
      el(
        "div",
        { class: "pack-job-step" },
        mark(isDone ? "ok" : isFailed ? "down" : isStopped ? "warn" : "busy"),
        el("span", { class: "pack-job-step-text", text: stepLine }),
      ),
      progressBar,
      metaParts.length
        ? el(
            "div",
            { class: "pack-job-meta" },
            metaParts.map((part) => el("span", { text: part })),
          )
        : null,
      isFailed && job.error ? notice("danger", job.error) : null,
      error ? notice("danger", error) : null,
      isActive
        ? el(
            "div",
            { class: "pack-job-actions" },
            el("button", {
              class: "btn sm",
              type: "button",
              id: "pack-job-stop-btn",
              disabled: Boolean(stopping || job.cancel_requested),
              text: stopping || job.cancel_requested ? "Stopping…" : "Stop",
              on: { click: () => onStop(job.job_id) },
            }),
            el("span", {
              class: "pack-job-hint",
              text: "Setup can be continued later from where it stopped.",
            }),
          )
        : el(
            "div",
            { class: "pack-job-actions" },
            el("button", {
              class: "btn sm",
              type: "button",
              text: "Dismiss",
              on: { click: () => onDismiss() },
            }),
          ),
    ),
  );

  return box;
}

function buildRemoveResultNotice(packName, report, onDismiss) {
  if (!report) return null;
  const removed = Array.isArray(report.removed_files) ? report.removed_files : [];
  const kept = Array.isArray(report.kept_shared)
    ? report.kept_shared
    : Array.isArray(report.kept_shared_files)
      ? report.kept_shared_files
      : [];

  const body = el("div", { class: "pack-remove-result", attrs: { role: "status" } });
  body.append(
    el("div", {
      class: "pack-remove-result-title",
      text: (packName || report.pack_id || "Pack") + " removed.",
    }),
  );

  if (removed.length) {
    const list = el("ul", { class: "pack-file-list" });
    for (const file of removed) {
      list.append(el("li", { text: String(file) }));
    }
    body.append(
      el("div", { class: "pack-remove-group-label", text: "Removed:" }),
      list,
    );
  } else {
    body.append(
      el("p", {
        class: "pack-remove-note",
        text: "No pack-specific files needed to be removed.",
      }),
    );
  }

  if (kept.length) {
    const list = el("ul", { class: "pack-file-list" });
    for (const file of kept) {
      list.append(el("li", { text: String(file) }));
    }
    body.append(
      el("div", {
        class: "pack-remove-group-label",
        text: "Kept because another pack still uses them:",
      }),
      list,
    );
  }

  if (onDismiss) {
    body.append(
      el(
        "div",
        { class: "pack-remove-result-actions" },
        el("button", {
          class: "btn sm quiet",
          type: "button",
          text: "Dismiss",
          on: { click: onDismiss },
        }),
      ),
    );
  }

  return body;
}

function buildPlanSection({
  pack,
  plan,
  planLoading,
  planError,
  withoutLocalModel,
  hasActiveJob,
  startingPackId,
  confirmingRemoveId,
  removingPackId,
  actionError,
  onToggleWithoutLocalModel,
  onStartSetup,
  onRequestRemove,
  onCancelRemove,
  onConfirmRemove,
  onRetryPlan,
}) {
  const wrap = el("div", {
    class: "pack-plan", id: "pack-plan-" + pack.id,
    attrs: { "aria-busy": Boolean(planLoading) },
  });

  if (planLoading) {
    // Never leave an older plan actionable while checking a different model choice.
    wrap.append(skeleton(2, "setup plan"));
    return wrap;
  }

  if (planError) {
    wrap.append(
      notice("danger", planError, {
        actions: [
          el("button", {
            class: "btn sm",
            type: "button",
            text: "Try again",
            on: { click: () => onRetryPlan(pack.id) },
          }),
        ],
      }),
    );
    return wrap;
  }

  if (!plan) {
    return wrap;
  }

  // Local model choice or no-fit explanation
  const lm = plan.local_model && typeof plan.local_model === "object" ? plan.local_model : null;
  if (lm) {
    if (lm.status === "selected") {
      wrap.append(
        el(
          "div",
          { class: "pack-model-box" },
          el("div", {
            class: "pack-model-title",
            text: "Local model: " + (lm.label || lm.pick_id || "Selected"),
          }),
          lm.reason ? el("p", { class: "pack-model-reason", text: lm.reason }) : null,
        ),
      );
    } else if (lm.status === "existing_server") {
      if (lm.note) wrap.append(el("p", { class: "pack-model-reason", text: lm.note }));
    } else if (lm.status === "no_fit") {
      const noFitBox = el(
        "div",
        { class: "pack-model-box is-warn" },
        el("div", { class: "pack-model-title", text: "No local model fits this computer" }),
        lm.reason ? el("p", { class: "pack-model-reason", text: lm.reason }) : null,
        lm.offer ? el("p", { class: "pack-model-reason", text: lm.offer }) : null,
      );
      if (lm.can_run_without_local_model) {
        const cbId = "pack-no-local-" + pack.id;
        noFitBox.append(
          el(
            "label",
            { class: "pack-no-local-toggle", attrs: { for: cbId } },
            el("input", {
              type: "checkbox",
              id: cbId,
              checked: Boolean(withoutLocalModel),
              on: {
                change: (ev) => onToggleWithoutLocalModel(pack.id, ev.target.checked),
              },
            }),
            el("span", { text: "Set up this pack without a local model" }),
          ),
        );
      }
      wrap.append(noFitBox);
    } else if (lm.status === "skipped_by_choice") {
      const cbId = "pack-no-local-" + pack.id;
      wrap.append(
        el(
          "div",
          { class: "pack-model-box" },
          el("div", { class: "pack-model-title", text: "Setting up without a local model" }),
          el("p", {
            class: "pack-model-reason",
            text: "Eva will use your configured cloud or remote model.",
          }),
          el(
            "label",
            { class: "pack-no-local-toggle", attrs: { for: cbId } },
            el("input", {
              type: "checkbox",
              id: cbId,
              checked: true,
              on: {
                change: (ev) => onToggleWithoutLocalModel(pack.id, ev.target.checked),
              },
            }),
            el("span", { text: "Set up this pack without a local model" }),
          ),
        ),
      );
    }
  }

  // Disk & download summary
  const downloadSummary = formatDownloadSize(plan.total_download_bytes);
  const diskNeeded =
    typeof plan.total_disk_bytes === "number" && plan.total_disk_bytes > 0
      ? formatSize(plan.total_disk_bytes) + " disk needed"
      : "No extra disk space needed";
  const diskFree =
    typeof plan.free_disk_bytes === "number" && Number.isFinite(plan.free_disk_bytes)
      ? formatSize(plan.free_disk_bytes) + " free"
      : "";

  wrap.append(
    el(
      "div",
      { class: "pack-plan-totals" },
      el("span", { class: "pack-plan-total-item", text: downloadSummary }),
      el("span", {
        class: "pack-plan-total-item",
        text: diskFree ? diskNeeded + " (" + diskFree + ")" : diskNeeded,
      }),
    ),
  );

  // Ordered steps
  const steps = Array.isArray(plan.steps) ? plan.steps : [];
  if (steps.length) {
    const list = el("ol", { class: "pack-steps-list" });
    for (const step of steps) {
      const sizeParts = [];
      if (typeof step.download_bytes === "number" && step.download_bytes > 0) {
        sizeParts.push(formatSize(step.download_bytes) + " download");
      }
      if (typeof step.disk_bytes === "number" && step.disk_bytes > 0) {
        sizeParts.push(formatSize(step.disk_bytes) + " on disk");
      }
      list.append(
        el(
          "li",
          { class: "pack-step-item" + (step.done ? " is-done" : "") },
          mark(step.done ? "ok" : "idle"),
          el(
            "div",
            { class: "pack-step-main" },
            el("span", { class: "pack-step-desc", text: step.description || step.id || "Step" }),
            sizeParts.length
              ? el("span", { class: "pack-step-size", text: sizeParts.join(" · ") })
              : null,
          ),
          step.done ? chip("Done", "ok") : null,
        ),
      );
    }
    wrap.append(
      el("div", { class: "group-label", text: "Plan steps" }),
      list,
    );
  }

  if (plan.refusal && !plan.can_apply) {
    wrap.append(notice("warn", plan.refusal));
  }

  if (actionError) {
    wrap.append(notice("danger", actionError));
  }

  // Actions
  const st = packStatusInfo(pack.status);
  const isInstalled = st.label === "Ready" || st.label === "Partly set up";
  const isStarting = startingPackId === pack.id;
  const isRemoving = removingPackId === pack.id;
  const isConfirmingRemove = confirmingRemoveId === pack.id;

  if (isConfirmingRemove) {
    wrap.append(
      el(
        "div",
        { class: "pack-remove-confirm", attrs: { role: "alert" } },
        el("span", {
          class: "pack-remove-confirm-text",
          text:
            "Remove " +
            (pack.name || pack.id) +
            "? Files still used by another pack will be kept.",
        }),
        el("button", {
          class: "btn sm danger",
          id: "pack-confirm-" + pack.id,
          type: "button",
          disabled: isRemoving,
          text: isRemoving ? "Removing…" : "Confirm remove",
          on: { click: () => onConfirmRemove(pack.id) },
        }),
        el("button", {
          class: "btn sm",
          id: "pack-cancel-" + pack.id,
          type: "button",
          disabled: isRemoving,
          text: "Cancel",
          on: { click: () => onCancelRemove() },
        }),
      ),
    );
  } else {
    const actions = el("div", { class: "pack-plan-actions" });
    const setupLabel =
      st.label === "Partly set up"
        ? "Continue setup"
        : st.label === "Ready"
          ? "Check setup"
          : "Set up";
    actions.append(
      el("button", {
        class: "btn sm primary",
        id: "pack-setup-" + pack.id,
        type: "button",
        disabled: Boolean(!plan.can_apply || hasActiveJob || isStarting || isRemoving),
        text: isStarting ? "Starting…" : setupLabel,
        on: {
          click: () =>
            onStartSetup(pack.id, {
              withoutLocalModel: Boolean(withoutLocalModel),
              downloadOwnModel: false,
            }),
        },
      }),
    );

    if (isInstalled) {
      actions.append(
        el("button", {
          class: "btn sm",
          id: "pack-remove-" + pack.id,
          type: "button",
          disabled: Boolean(hasActiveJob || isStarting || isRemoving),
          text: "Remove",
          on: { click: () => onRequestRemove(pack.id) },
        }),
      );
    }

    wrap.append(actions);
  }

  return wrap;
}

export function renderPacks(
  root,
  {
    loading,
    error,
    packsData,
    expandedPackIds,
    plansById = {},
    planLoadingById = {},
    planErrorsById = {},
    withoutLocalModelById = {},
    activeJob = null,
    stoppingJob = false,
    jobError = "",
    startingPackId = "",
    confirmingRemoveId = "",
    removingPackId = "",
    actionErrorsById = {},
    removeResultsById = {},
    onTogglePack,
    onToggleWithoutLocalModel,
    onStartSetup,
    onStopJob,
    onDismissJob,
    onRequestRemove,
    onCancelRemove,
    onConfirmRemove,
    onDismissRemoveResult,
    onRetryPlan,
    onRetry,
  },
) {
  const focused = root.contains(document.activeElement) ? document.activeElement : null;
  const priorPack = focused?.closest(".pack-card");
  clear(root);

  const page = el(
    "div",
    { class: "view packs-view" },
    el(
      "div",
      { class: "page-head" },
      el(
        "div",
        { class: "page-head-main" },
        el("h1", { class: "title", text: "What do you want to use Eva for?", tabindex: -1 }),
      ),
    ),
  );

  const jobPanel = buildActiveJobPanel({
    job: activeJob,
    stopping: stoppingJob,
    error: jobError,
    onStop: onStopJob,
    onDismiss: onDismissJob,
  });
  if (jobPanel) {
    page.append(jobPanel);
  }

  if (loading && !packsData) {
    const loadPanel = panel("Loading packs");
    loadPanel.body.append(skeleton(4, "packs"));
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
    page.append(notice("danger", error, { title: "Could not load packs", actions: [retryBtn] }));
    root.append(page);
    return;
  }

  const packs = Array.isArray(packsData && packsData.packs) ? packsData.packs : [];
  if (!packs.length) {
    const emptyPanel = panel("Packs", { count: 0 });
    emptyPanel.body.append(empty("No packs are available on this computer."));
    page.append(emptyPanel.el);
    root.append(page);
    return;
  }

  const activeState = activeJob ? String(activeJob.state || "").toLowerCase() : "";
  const hasActiveJob = activeState === "waiting" || activeState === "running";

  const grid = el("div", { class: "pack-cards", attrs: { role: "list", "aria-label": "Available packs" } });

  for (const pack of packs) {
    const st = packStatusInfo(pack.status);
    const isOpen = Boolean(expandedPackIds && expandedPackIds.has(pack.id));
    const pending = Boolean(planLoadingById[pack.id]);
    const plan = pending || planErrorsById[pack.id] ? null : plansById[pack.id] || null;
    const downloadBytes =
      plan && typeof plan.total_download_bytes === "number"
        ? plan.total_download_bytes
        : typeof pack.download_bytes === "number"
          ? pack.download_bytes
          : null;
    const diskBytes =
      plan && typeof plan.total_disk_bytes === "number"
        ? plan.total_disk_bytes
        : typeof pack.disk_bytes === "number"
          ? pack.disk_bytes
          : null;
    const hasPlanSizeNumbers =
      (typeof downloadBytes === "number" && downloadBytes > 0) ||
      (typeof diskBytes === "number" && diskBytes > 0);

    const rawNeeds = Array.isArray(pack.needs) ? pack.needs.filter(Boolean) : [];
    const filteredNeeds = hasPlanSizeNumbers
      ? rawNeeds.filter((phrase) => !isSizeNeedPhrase(phrase))
      : rawNeeds;
    const needsLine = filteredNeeds.map(cleanNeedPhrase).filter(Boolean).join(" · ");

    const lm =
      (plan && plan.local_model && typeof plan.local_model === "object" ? plan.local_model : null) ||
      (pack.local_model && typeof pack.local_model === "object" ? pack.local_model : null);
    const isExistingServer = Boolean(lm && lm.status === "existing_server");
    const removeResult = removeResultsById ? removeResultsById[pack.id] : null;

    const card = el("article", {
      class: "pack-card" + (isOpen ? " is-open" : ""),
      attrs: { role: "listitem", "data-pack-id": pack.id },
    });

    const head = el(
      "div",
      { class: "pack-card-head" },
      el("h2", { class: "pack-card-name", text: pack.name || pack.id }),
      el(
        "div",
        { class: "pack-card-meta" },
        isOpen && plan ? null : el("span", {
          class: "pack-size-text", text: pending ? "Checking…" : downloadBytes === null ? "" : formatDownloadSize(downloadBytes),
        }),
        el(
          "span",
          { class: "pack-state is-" + st.markState },
          mark(st.markState),
          el("span", { text: st.label }),
        ),
      ),
    );

    const summaryText = firstSentence(pack.summary);
    const body = el(
      "div",
      { class: "pack-card-body" },
      head,
      summaryText ? el("p", { class: "pack-card-summary", text: summaryText }) : null,
    );

    if (needsLine) {
      body.append(el("p", { class: "pack-needs-line", text: needsLine }));
    }

    if (isExistingServer) {
      const serverLabel = lm.label || lm.model || lm.address || "Local server";
      body.append(
        el(
          "div",
          { class: "pack-existing-model" },
          el("span", {
            class: "pack-existing-model-text",
            text: "Uses the model already answering here: " + serverLabel,
          }),
          el("button", {
            class: "btn link sm pack-own-model-btn",
            id: "pack-own-model-" + pack.id,
            type: "button",
            disabled: Boolean(
              pending || hasActiveJob || startingPackId || removingPackId === pack.id,
            ),
            text: "Download this pack's own model instead",
            on: {
              click: () =>
                onStartSetup(pack.id, {
                  withoutLocalModel: false,
                  downloadOwnModel: true,
                }),
            },
          }),
        ),
      );
    }

    if (st.missing.length) {
      const missingList = el("ul", { class: "pack-missing-list" });
      for (const item of st.missing) {
        missingList.append(el("li", { text: item }));
      }
      body.append(
        el(
          "div",
          { class: "pack-missing-box" },
          el("div", { class: "pack-missing-label", text: "Still missing:" }),
          missingList,
        ),
      );
    }

    if (!isOpen && actionErrorsById[pack.id]) body.append(notice("danger", actionErrorsById[pack.id]));
    if (removeResult) {
      body.append(
        buildRemoveResultNotice(pack.name || pack.id, removeResult, () =>
          onDismissRemoveResult(pack.id),
        ),
      );
    }

    body.append(
      el(
        "div",
        { class: "pack-card-foot" },
        el("button", {
          class: "btn sm",
          type: "button",
          id: "pack-toggle-" + pack.id,
          attrs: {
            "aria-expanded": String(isOpen),
            "aria-controls": isOpen ? "pack-plan-" + pack.id : null,
            "aria-label": (isOpen ? "Hide plan for " : "View plan for ") + (pack.name || pack.id),
          },
          text: isOpen ? "Hide plan" : "View plan",
          on: { click: () => onTogglePack(pack.id, !isOpen) },
        }),
      ),
    );

    if (isOpen) {
      body.append(
        buildPlanSection({
          pack,
          plan,
          planLoading: pending,
          planError: planErrorsById[pack.id] || "",
          withoutLocalModel: Boolean(withoutLocalModelById[pack.id]),
          hasActiveJob,
          startingPackId,
          confirmingRemoveId,
          removingPackId,
          actionError: actionErrorsById[pack.id] || "",
          onToggleWithoutLocalModel,
          onStartSetup,
          onRequestRemove,
          onCancelRemove,
          onConfirmRemove,
          onRetryPlan,
        }),
      );
    }

    card.append(body);
    grid.append(card);
  }

  page.append(grid);
  root.append(page);
  const id = priorPack?.dataset.packId;
  if (!id) return;
  const toggle = document.getElementById("pack-toggle-" + id);
  if (!toggle) return;
  let next = document.getElementById(focused.id);
  if (focused.id === "pack-remove-" + id) next = document.getElementById("pack-cancel-" + id);
  if (focused.id === "pack-cancel-" + id) next = document.getElementById("pack-remove-" + id);
  if (focused.id === "pack-no-local-" + id || focused.dataset.restoreChoice) {
    if (planLoadingById[id]) toggle.dataset.restoreChoice = "true";
    else next = document.getElementById("pack-no-local-" + id);
  }
  const target = next && !next.disabled ? next : toggle;
  target.focus({ preventScroll: true });
  requestAnimationFrame(() => {
    if (target !== document.activeElement) return;
    const plan = toggle.closest(".pack-card").querySelector(".pack-plan");
    const justLoaded = plan && priorPack.querySelector('[aria-busy="true"]') && !planLoadingById[id];
    if (justLoaded && target === toggle) toggle.closest(".pack-card").scrollIntoView({ block: "start" });
    else target.scrollIntoView({ block: "nearest" });
  });
}
