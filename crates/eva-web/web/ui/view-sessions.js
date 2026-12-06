// Coding sessions view: list recent worker sessions, inspect turns, end, and resume.

import { clear, el, formatClockTime, formatDateTime, friendlyWorkerName } from "./dom.js";
import { chip, commandBox, empty, notice, panel, skeleton } from "./components.js";

function sessionStatusChip(ended) {
  return ended ? chip("Ended") : chip("Active", "ok");
}

function speakerLabel(raw) {
  const s = String(raw || "").trim().toLowerCase();
  if (s === "user" || s === "human") return "You";
  if (s === "assistant" || s === "worker" || s === "model") return "Worker";
  if (!s) return "Turn";
  return s.charAt(0).toUpperCase() + s.slice(1);
}

function turnsCountText(count) {
  if (typeof count !== "number" || !Number.isFinite(count)) return "";
  return count === 1 ? "1 turn" : count + " turns";
}

function buildDetailPanel({
  selectedSummary,
  detailLoading,
  detailError,
  detailData,
  listFolder,
  endingId,
  resumingId,
  actionError,
  actionNotice,
  resumeResult,
  onEndSession,
  onResumeSession,
}) {
  const detailPanel = panel("Session details", { id: "session-detail-panel" });

  if (!selectedSummary && !detailData) {
    detailPanel.body.append(
      empty("Select a session to inspect recent turns, end it, or resume it in your terminal."),
    );
    return detailPanel.el;
  }

  const active = detailData || selectedSummary;
  const sessionId = active.id || "";
  const title = active.title || sessionId;
  const workerName = friendlyWorkerName(active.tool || active.harness || "worker") || "Worker";
  const folder = active.folder || listFolder || "";
  const ended = Boolean(active.ended);
  const when = active.updated || active.when || active.date || "";
  const isEnding = endingId === sessionId;
  const isResuming = resumingId === sessionId;

  const head = el(
    "div",
    { class: "session-detail-head" },
    el("h3", { class: "session-detail-title", text: title }),
    el(
      "div",
      { class: "session-detail-meta" },
      chip(workerName),
      sessionStatusChip(ended),
      when ? el("span", { text: "Updated " + (formatDateTime(when) || when) }) : null,
    ),
    folder ? el("div", { class: "session-row-path", text: folder }) : null,
    el("div", { class: "session-detail-id", text: "ID: " + sessionId }),
  );
  detailPanel.body.append(head);

  const actions = el(
    "div",
    { class: "session-detail-actions" },
    el("button", {
      class: "btn sm primary",
      type: "button",
      disabled: isResuming || isEnding,
      text: isResuming ? "Preparing…" : "Resume",
      attrs: { "data-session-action": "resume", "data-session-id": sessionId },
      on: { click: () => onResumeSession(sessionId, folder) },
    }),
    el("button", {
      class: "btn sm",
      type: "button",
      disabled: ended || isEnding || isResuming,
      text: isEnding ? "Ending…" : ended ? "Ended" : "End session",
      attrs: { "data-session-action": "end", "data-session-id": sessionId },
      on: { click: () => onEndSession(sessionId, folder) },
    }),
  );
  detailPanel.body.append(actions);

  if (actionError) {
    detailPanel.body.append(notice("danger", actionError));
  } else if (actionNotice) {
    detailPanel.body.append(notice("ok", actionNotice));
  }

  if (resumeResult && resumeResult.command) {
    detailPanel.body.append(
      el(
        "div",
        { class: "session-resume-box", attrs: { "data-session-resume-box": sessionId } },
        el("div", {
          class: "session-resume-label",
          text: "Run this command in your terminal to resume the session:",
        }),
        commandBox(resumeResult.command),
      ),
    );
  }

  if (detailLoading && !detailData) {
    detailPanel.body.append(skeleton(4, "session turns"));
    return detailPanel.el;
  }

  if (detailError) {
    detailPanel.body.append(notice("danger", detailError, { title: "Could not load turns" }));
    return detailPanel.el;
  }

  const turns = Array.isArray(detailData && detailData.turns) ? detailData.turns : [];
  const totalTurns =
    detailData && typeof detailData.total_turns === "number" ? detailData.total_turns : turns.length;

  detailPanel.body.append(
    el(
      "div",
      { class: "session-turns-heading" },
      el("span", { class: "group-label", text: "Recent turns" }),
      el("span", { class: "muted", text: turnsCountText(totalTurns) }),
    ),
  );

  if (!turns.length) {
    detailPanel.body.append(empty("No turns recorded for this session yet."));
    return detailPanel.el;
  }

  const list = el("ol", { class: "session-turns-list", attrs: { "data-session-turns": sessionId } });
  for (const turn of turns) {
    if (!turn) continue;
    const isUser = String(turn.speaker || "").toLowerCase() === "user";
    const ts = turn.timestamp ? formatClockTime(turn.timestamp) || turn.timestamp : "";
    list.append(
      el(
        "li",
        { class: "session-turn" + (isUser ? " is-user" : "") },
        el(
          "div",
          { class: "session-turn-head" },
          el("span", { class: "session-turn-speaker", text: speakerLabel(turn.speaker) }),
          ts ? el("span", { text: ts }) : null,
        ),
        el("p", { class: "session-turn-text", text: turn.text || "" }),
      ),
    );
  }
  detailPanel.body.append(list);

  return detailPanel.el;
}

export function renderSessions(
  root,
  {
    loading = false,
    error = "",
    data = null,
    folderQuery = "",
    selectedId = "",
    detailLoading = false,
    detailError = "",
    detailData = null,
    endingId = "",
    resumingId = "",
    actionError = "",
    actionNotice = "",
    resumeResultById = {},
    onFolderChange,
    onFolderSubmit,
    onRefresh,
    onSelectSession,
    onEndSession,
    onResumeSession,
    onRetry,
  },
) {
  const prevInput = document.getElementById("sessions-folder-input");
  const hadFocus = prevInput && document.activeElement === prevInput;
  const selStart = hadFocus ? prevInput.selectionStart : null;
  const selEnd = hadFocus ? prevInput.selectionEnd : null;

  clear(root);

  const sessions = Array.isArray(data && data.sessions) ? data.sessions : [];
  const listFolder = (data && data.folder) || folderQuery || "";

  const page = el(
    "div",
    { class: "view" },
    el(
      "div",
      { class: "page-head" },
      el(
        "div",
        { class: "page-head-main" },
        el("h1", { class: "title", text: "Coding sessions", tabindex: -1 }),
        el("p", {
          class: "lede",
          text: "Recent coding sessions from workers on this computer. Inspect turns, end active sessions, or resume one in your terminal.",
        }),
      ),
      el(
        "div",
        { class: "page-head-actions" },
        el("button", {
          class: "btn sm",
          type: "button",
          disabled: Boolean(loading),
          text: loading ? "Refreshing…" : "Refresh",
          on: { click: () => onRefresh() },
        }),
      ),
    ),
  );

  const folderInput = el("input", {
    type: "text",
    id: "sessions-folder-input",
    class: "sessions-folder-input",
    value: folderQuery,
    placeholder: "/home/user/demo-repo",
    attrs: { "aria-label": "Folder path" },
    on: {
      input: (ev) => onFolderChange(ev.target.value),
    },
  });

  const folderForm = el(
    "form",
    {
      class: "sessions-folder-form",
      on: {
        submit: (ev) => {
          ev.preventDefault();
          onFolderSubmit(folderInput.value);
        },
      },
    },
    folderInput,
    el("button", {
      class: "btn sm",
      type: "submit",
      disabled: Boolean(loading),
      text: "Load folder",
    }),
  );

  page.append(el("div", { class: "sessions-toolbar" }, folderForm));

  if (loading && !data) {
    const loadPanel = panel("Loading coding sessions");
    loadPanel.body.append(skeleton(5, "coding sessions"));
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
    page.append(
      notice("danger", error, { title: "Could not load coding sessions", actions: [retryBtn] }),
    );
    root.append(page);
    return;
  }

  const listPanel = panel("Recent sessions", { count: sessions.length, id: "sessions-list-panel" });

  if (!sessions.length) {
    listPanel.body.append(
      empty("No coding sessions found for this folder.", {
        detail: listFolder
          ? "Checked " + listFolder + ". Start a worker session or pick another folder."
          : "Start a worker session in a project folder, then refresh.",
      }),
    );
  } else {
    const ul = el("ul", { class: "sessions-list" });
    for (const s of sessions) {
      if (!s || !s.id) continue;
      const isSelected = selectedId === s.id;
      const workerName = friendlyWorkerName(s.tool || s.harness || "worker") || "Worker";
      const folder = s.folder || listFolder || "";
      const when = s.updated || s.when || s.date || "";
      const turnsLabel = turnsCountText(s.turns);
      const shortId = s.id.length > 12 ? s.id.slice(0, 12) : s.id;

      ul.append(
        el(
          "li",
          null,
          el(
            "button",
            {
              class: "session-row" + (isSelected ? " is-selected" : ""),
              type: "button",
              attrs: {
                "data-session-id": s.id,
                "aria-pressed": String(isSelected),
              },
              on: { click: () => onSelectSession(s.id) },
            },
            el(
              "div",
              { class: "session-row-top" },
              el("span", { class: "session-row-title", text: s.title || s.id }),
              el(
                "span",
                { class: "session-row-badges" },
                chip(workerName),
                sessionStatusChip(Boolean(s.ended)),
              ),
            ),
            folder ? el("div", { class: "session-row-path", text: folder }) : null,
            el(
              "div",
              { class: "session-row-meta" },
              el("span", { text: shortId }),
              turnsLabel ? el("span", { text: turnsLabel }) : null,
              when ? el("span", { text: formatDateTime(when) || when }) : null,
            ),
          ),
        ),
      );
    }
    listPanel.body.append(ul);
  }

  const selectedSummary = sessions.find((s) => s && s.id === selectedId) || null;
  const detailNode = buildDetailPanel({
    selectedSummary,
    detailLoading,
    detailError,
    detailData: detailData && detailData.id === selectedId ? detailData : null,
    listFolder,
    endingId,
    resumingId,
    actionError,
    actionNotice,
    resumeResult: selectedId ? resumeResultById[selectedId] || null : null,
    onEndSession,
    onResumeSession,
  });

  page.append(el("div", { class: "sessions-layout" }, listPanel.el, detailNode));
  root.append(page);

  if (hadFocus) {
    const nextInput = document.getElementById("sessions-folder-input");
    if (nextInput) {
      nextInput.focus({ preventScroll: true });
      if (selStart !== null && selEnd !== null) {
        try {
          nextInput.setSelectionRange(selStart, selEnd);
        } catch (_err) {
          // Ignore selection errors.
        }
      }
    }
  }
}
