// Last file change summary, inline diff, and Undo/Redo for Eva Native in Chat and Work.

import { request } from "./api.js";
import { icon } from "./components.js";
import { el } from "./dom.js";

const BUSY_TITLE = "Eva is at work here.";
const MAX_PREVIEW_FILES = 8;
const MINUS = "\u2212";
const POLL_MS = 1500;

const places = new Map();
let active = null;
let activeAbort = null;
let pollTimer = null;
let recheckTimer = null;
let listenersBound = false;

export function chatChangePlace(agent, thread) {
  const id = thread || "main";
  return {
    key: "chat:" + agent + ":" + id,
    base: "/api/dots/" + encodeURIComponent(agent) + "/threads/" + encodeURIComponent(id),
  };
}

export function workChangePlace(id) {
  return {
    key: "work:" + id,
    base: "/api/local/work-sessions/" + encodeURIComponent(id),
  };
}

export function isNativeChat(messages) {
  return Array.isArray(messages) && messages.some((m) => m && (m.route_engine === "harness" || m.route_engine === "eva"));
}

function normalizePlace(place) {
  if (!place) return null;
  if (typeof place === "object" && place.key && place.base) return place;
  if (place.kind === "work" && place.id) return workChangePlace(place.id);
  if (place.kind === "chat" && place.agent) return chatChangePlace(place.agent, place.thread);
  return null;
}

function entryFor(place) {
  const norm = normalizePlace(place);
  if (!norm) return null;
  let st = places.get(norm.key);
  if (!st) {
    st = {
      key: norm.key,
      base: norm.base,
      node: el("section", { class: "last-change", attrs: { "aria-label": "Last change", "data-last-change": "" } }),
      change: null,
      openLines: false,
      linesId: "",
      loadingLines: false,
      question: null,
      sentence: "",
      sentenceUndone: null,
      spoken: "",
      inflight: false,
      busy: false,
      serverBusy: false,
      outcome: "",
      reqSeq: 0,
      onUpdate: null,
    };
    places.set(norm.key, st);
  }
  return st;
}

function stopPoll() {
  if (pollTimer) {
    clearTimeout(pollTimer);
    pollTimer = null;
  }
}

function stopRecheck() {
  if (recheckTimer) {
    clearTimeout(recheckTimer);
    recheckTimer = null;
  }
}

function stopTimers() {
  stopPoll();
  stopRecheck();
}

function abortActive() {
  if (!activeAbort) return;
  try {
    activeAbort.abort();
  } catch (_err) {
    // Ignore abort errors.
  }
  activeAbort = null;
}

function isBusy(st) {
  return Boolean(st.busy || st.serverBusy);
}

function schedulePoll(st) {
  stopPoll();
  if (typeof document === "undefined" || document.hidden) return;
  if (!active || active.key !== st.key) return;
  if (!st.serverBusy && !st.change?.working) return;
  if (active.canRefresh && !active.canRefresh()) return;
  stopRecheck();
  const key = st.key;
  pollTimer = setTimeout(() => {
    pollTimer = null;
    if (document.hidden || !active || active.key !== key) return;
    if (active.canRefresh && !active.canRefresh()) return;
    const cur = places.get(key);
    if (!cur) return;
    if (cur.inflight) {
      schedulePoll(cur);
      return;
    }
    void refresh(active.place, { canRefresh: active.canRefresh, onUpdate: active.onUpdate, keepSentence: true });
  }, POLL_MS);
}

function scheduleRecheck(st) {
  stopRecheck();
  if (typeof document === "undefined" || document.hidden) return;
  if (!active || active.key !== st.key) return;
  if (active.canRefresh && !active.canRefresh()) return;
  const key = st.key;
  recheckTimer = setTimeout(() => {
    recheckTimer = null;
    if (document.hidden || !active || active.key !== key) return;
    if (active.canRefresh && !active.canRefresh()) return;
    const cur = places.get(key);
    if (!cur || cur.inflight) return;
    void refresh(active.place, { canRefresh: active.canRefresh, onUpdate: active.onUpdate, keepSentence: true });
  }, POLL_MS);
}

function bindWindowListeners() {
  if (listenersBound || typeof window === "undefined") return;
  listenersBound = true;
  const onReturn = () => {
    if (document.hidden) {
      stopTimers();
      return;
    }
    if (!active) return;
    const st = places.get(active.key);
    if (st?.inflight) return;
    if (active.canRefresh && !active.canRefresh()) return;
    void refresh(active.place, { canRefresh: active.canRefresh, onUpdate: active.onUpdate, keepSentence: true });
  };
  window.addEventListener("focus", onReturn);
  document.addEventListener("visibilitychange", onReturn);
}

function hasRows(change) {
  return Boolean(change && Array.isArray(change.files) && change.files.some((f) => Array.isArray(f?.rows)));
}

function totalFiles(change) {
  const n = Number(change?.total);
  if (Number.isFinite(n) && n > 0) return n;
  return (Array.isArray(change?.files) ? change.files.length : 0) + (Number(change?.more_files) || 0);
}

function plural(n, one, many) {
  return n + " " + (n === 1 ? one : many);
}

function lineCounts(added, removed) {
  const a = Number(added) || 0;
  const r = Number(removed) || 0;
  const parts = [];
  if (a > 0) parts.push("+" + a);
  if (r > 0) parts.push(MINUS + r);
  if (!parts.length) return "";
  return parts.join(" ") + (a + r === 1 ? " line" : " lines");
}

/** Files left as they are (after an undo or after a redo). */
function stayedOf(change) {
  return Array.isArray(change?.files) ? change.files.filter((f) => f?.stays) : [];
}

function partlyOf(change) {
  return change?.undone && Array.isArray(change.files) ? change.files.filter((f) => !f?.stays && f?.partly) : [];
}

function missedOf(change) {
  return Array.isArray(change?.missed) ? change.missed.map((s) => String(s || "").trim()).filter(Boolean) : [];
}

function undoCounts(change) {
  const hasServer =
    typeof change?.back === "number" ||
    typeof change?.partly === "number" ||
    typeof change?.left === "number";
  if (hasServer) {
    return {
      hasServer: true,
      back: Math.max(0, Number(change.back) || 0),
      partly: Math.max(0, Number(change.partly) || 0),
      left: Math.max(0, Number(change.left) || 0),
    };
  }
  const files = Array.isArray(change?.files) ? change.files : [];
  const left = files.filter((f) => f?.stays).length;
  const partly = files.filter((f) => !f?.stays && f?.partly).length;
  const total = totalFiles(change);
  const back = Math.max(0, total - left - partly);
  return { hasServer: false, back, partly, left };
}

function undoneStatusText(change) {
  const { back, partly, left } = undoCounts(change);
  const parts = [];
  if (back > 0) {
    parts.push(plural(back, "file", "files") + (back === 1 ? " is as before" : " are as before"));
  }
  if (partly > 0) {
    parts.push(
      parts.length
        ? partly + " back only in part"
        : plural(partly, "file", "files") + (partly === 1 ? " is back only in part" : " are back only in part"),
    );
  }
  if (left > 0) {
    parts.push(
      parts.length
        ? left + (left === 1 ? " stays as it is" : " stay as they are")
        : plural(left, "file", "files") + (left === 1 ? " stays as it is" : " stay as they are"),
    );
  }
  if (!parts.length) return "Undone";
  return "Undone · " + parts.join(", ");
}

function staySentence(file) {
  const reason = String(file.stays || "").trim();
  const path = String(file.path || "");
  if (!reason) return path + " stays as it is.";
  const text = reason.startsWith(path) ? reason : path + " " + reason;
  return /[.!?]$/.test(text) ? text : text + ".";
}

function partlyDoneSentence(file) {
  return "Only the newest part of " + String(file.path || "") + " went back, because somebody changed it in between.";
}

function backSentence(file) {
  const path = String(file.path || "");
  if (file.partly) return "Only the newest part of " + path + " goes back, because somebody changed it in between.";
  if (file.new_file) return path + " goes away, it is new.";
  if (file.deleted_by_command || file.deleted) return path + " comes back.";
  const removed = Number(file.removed) || 0;
  if (removed > 0) return path + " gets its " + (removed === 1 ? "1 old line" : removed + " old lines") + " back.";
  const added = Number(file.added) || 0;
  if (added > 0) return path + " loses its " + (added === 1 ? "1 new line" : added + " new lines") + ".";
  return path + " goes back to how it was before.";
}

function statusLead(outcome) {
  if (outcome === "stopped") return "Stopped";
  if (outcome === "failed") return "Not finished";
  return "Done";
}

function buildStatusLine(st) {
  const ch = st.change;
  if (ch.undone) {
    const mark = icon("reset");
    mark.classList.add("last-change-undo-mark");
    return el("p", { class: "last-change-line" }, mark, undoneStatusText(ch));
  }
  const files = totalFiles(ch);
  const lines = lineCounts(ch.added, ch.removed);
  const summary = [files ? plural(files, "file", "files") : "", lines].filter(Boolean).join(", ");
  const lead = statusLead(st.outcome);
  const nodes = [];
  if (lead === "Done") {
    const check = icon("check");
    check.classList.add("last-change-check");
    nodes.push(check);
  }
  nodes.push(el("span", {}, lead + (summary ? " · " + summary : "")));
  if (ch.tests && typeof ch.tests === "object") {
    nodes.push(el("span", { class: "last-change-sep", text: "·", attrs: { "aria-hidden": "true" } }));
    const passed = ch.tests.passed === true;
    const why = typeof ch.tests.why === "string" ? ch.tests.why.trim() : "";
    const text = passed ? "tests passed" : why ? "not checked: " + why : "not checked";
    const line = typeof ch.tests.line === "string" && ch.tests.line.trim() ? ch.tests.line.trim() : null;
    nodes.push(el("span", { class: passed ? "last-change-ok" : "last-change-quiet", text, attrs: { title: line } }));
  }
  return el("p", { class: "last-change-line" }, ...nodes);
}

function buildDiffRows(rows) {
  const wrap = el("div", { class: "last-change-rows" });
  let lastOld = null;
  let lastNew = null;
  let offset = 0;
  for (const row of rows) {
    if (!row || typeof row !== "object") continue;
    const sign = row.sign === "+" ? "+" : row.sign === "-" ? "-" : " ";
    const n = Number(row.line);
    const numbered = Number.isFinite(n) && n > 0;
    let gap = false;
    if (numbered) {
      if (sign === "-") {
        if (lastOld === null) {
          offset = lastNew !== null ? lastNew + 1 - n : 0;
        } else if (n > lastOld + 1) {
          gap = true;
          lastNew = n + offset;
        }
        lastOld = n;
        offset -= 1;
      } else if (sign === "+") {
        if (lastNew !== null && n > lastNew + 1) {
          gap = true;
          lastOld = n - offset;
        }
        lastNew = n;
        offset += 1;
      } else {
        if (lastNew !== null) gap = n > lastNew + 1;
        else if (lastOld !== null) gap = n - offset > lastOld + 1;
        lastNew = n;
        if (lastOld !== null || gap) lastOld = n - offset;
      }
    }
    if (gap) wrap.append(el("div", { class: "last-change-gap", text: "···", attrs: { "aria-hidden": "true" } }));
    const kind = sign === "+" ? " is-add" : sign === "-" ? " is-del" : "";
    const glyph = sign === "-" ? MINUS : sign;
    const label = sign === "+" ? "added" : sign === "-" ? "removed" : "unchanged";
    wrap.append(
      el(
        "div",
        { class: "last-change-row" + kind, attrs: { "data-sign": sign } },
        el("span", { class: "last-change-sign", text: glyph, attrs: { "aria-label": label } }),
        el("code", { text: typeof row.text === "string" && row.text.length ? row.text : " " }),
      ),
    );
  }
  return wrap;
}

function buildDiff(st) {
  const box = el("div", { class: "last-change-diff", attrs: { role: "region", "aria-label": "Changed lines" } });
  if (st.loadingLines) {
    box.append(el("p", { class: "last-change-file-note", text: "Loading change…" }));
    return box;
  }
  const files = Array.isArray(st.change?.files) ? st.change.files : [];
  for (const file of files) {
    if (!file || typeof file !== "object") continue;
    const head = el(
      "div",
      { class: "last-change-file-head" },
      el("span", { class: "last-change-file-name", text: String(file.path || "") }),
      file.new_file ? el("span", { class: "last-change-tag is-new", text: "new file" }) : null,
      file.deleted ? el("span", { class: "last-change-tag is-del", text: "deleted" }) : null,
      file.unsure ? el("span", { class: "last-change-tag is-unsure", text: "while a command ran" }) : null,
    );
    const section = el("div", { class: "last-change-file" }, head);
    if (Array.isArray(file.rows) && file.rows.length) section.append(buildDiffRows(file.rows));
    if (file.more > 0) {
      section.append(el("div", { class: "last-change-more", text: "… " + plural(file.more, "more line", "more lines") }));
    }
    if (file.note) section.append(el("p", { class: "last-change-file-note", text: String(file.note) }));
    box.append(section);
  }
  if (st.change?.more_files > 0) {
    box.append(el("div", { class: "last-change-more-files", text: "… " + plural(st.change.more_files, "more file", "more files") }));
  }
  return box;
}

function buildMissedList(missed) {
  if (!missed.length) return null;
  const list = el("ul", { class: "last-change-missed" });
  for (const line of missed) list.append(el("li", { text: line }));
  return list;
}

function buildQuestionBox(st) {
  const look = st.question?.look || {};
  const also = st.question?.also || new Set();
  const rawFiles = Array.isArray(look.files) ? look.files.filter(Boolean) : [];
  const unsure = rawFiles.filter((f) => Boolean(f.unsure));
  const back = rawFiles.filter((f) => !f.unsure && !f.stays);
  const stays = rawFiles.filter((f) => !f.unsure && f.stays);
  const hasChoice = back.length > 0 || unsure.length > 0;
  const checkedCount = unsure.filter((f) => also.has(f.path)).length;
  const nothingChosen = back.length === 0 && checkedCount === 0;
  // One press is enough for work that was all Eva's. The ticks come only when somebody wants them.
  const choosing = Boolean(st.question?.choosing);
  const someSure = back.length > 0 || unsure.some((f) => f.partly && !f.stays);
  const title = hasChoice ? "Undo this change?" : "Nothing can come back";

  const ordered = [...back, ...stays];
  const shown = ordered.slice(0, MAX_PREVIEW_FILES);
  const extra = Math.max(0, ordered.length - MAX_PREVIEW_FILES) + (Number(look.more_files) || 0);

  let list = null;
  if (shown.length || extra > 0 || !hasChoice) {
    list = el("ul", { class: "last-change-list" });
    for (const file of shown) {
      const isStay = Boolean(file.stays);
      list.append(el("li", { class: isStay ? "last-change-stays" : "", text: isStay ? staySentence(file) : backSentence(file) }));
    }
    if (extra > 0) {
      list.append(el("li", { class: "last-change-stays", text: "and " + plural(extra, "more file", "more files") }));
    }
    if (!shown.length && !extra && !hasChoice) {
      list.append(el("li", { class: "last-change-stays", text: "None of these files can be put back." }));
    }
  }

  const busy = isBusy(st);
  let unsureBox = null;
  if (unsure.length > 0) {
    const heading =
      unsure.length === 1
        ? "Changed while a command ran. Eva cannot tell whether you wrote it:"
        : "Changed while a command ran. Eva cannot tell whether you wrote them:";
    const unsureList = el("div", { class: "last-change-unsure-list", attrs: { role: "group", "aria-label": heading } });
    if (choosing && unsure.length > 1) {
      const allInput = el("input", {
        type: "checkbox",
        checked: checkedCount === unsure.length,
        disabled: busy,
        attrs: { "data-lc-focus": "unsure-all", "data-lc-unsure-all": "" },
        on: {
          change: () => {
            if (allInput.checked) {
              for (const file of unsure) also.add(file.path);
            } else {
              also.clear();
            }
            draw(st, "unsure-all");
          },
        },
      });
      allInput.indeterminate = checkedCount > 0 && checkedCount < unsure.length;
      unsureList.append(
        el("label", { class: "last-change-check-row is-all" }, allInput, el("span", { text: "All of them" })),
      );
    }
    unsure.forEach((file, idx) => {
      if (!choosing) {
        unsureList.append(el("p", { class: "last-change-unsure-row", text: backSentence(file) }));
        return;
      }
      const focusKey = "unsure:" + idx;
      const input = el("input", {
        type: "checkbox",
        checked: also.has(file.path),
        disabled: busy,
        attrs: { "data-lc-focus": focusKey, "data-lc-unsure": String(file.path || "") },
        on: {
          change: () => {
            if (input.checked) also.add(file.path);
            else also.delete(file.path);
            draw(st, focusKey);
          },
        },
      });
      unsureList.append(
        el("label", { class: "last-change-check-row" }, input, el("span", { text: backSentence(file) })),
      );
    });
    unsureBox = el(
      "div",
      { class: "last-change-unsure" },
      el("p", { class: "last-change-unsure-head", text: heading }),
      unsureList,
    );
  }

  const missed = buildMissedList(missedOf(look.change?.missed ? look.change : st.change));
  const cmds = Array.isArray(look.commands) ? look.commands.filter(Boolean) : [];
  const later = Array.isArray(look.later_commands) ? look.later_commands.filter(Boolean) : [];
  const busyAttr = { title: busy ? BUSY_TITLE : null };
  const chooseHint =
    hasChoice && choosing && nothingChosen && !busy
      ? el("p", { id: "last-change-choose-hint", class: "last-change-hint", text: "Choose what goes back." })
      : null;

  const plain = !unsure.length || choosing;
  const button = (id, text, primary, key, click) =>
    el("button", {
      id,
      class: "btn last-change-btn" + (primary ? " primary" : ""),
      type: "button",
      text,
      disabled: busy,
      attrs: { ...busyAttr, "data-lc-focus": key, "aria-busy": primary && st.inflight ? "true" : null },
      on: { click },
    });
  const actions = hasChoice
    ? [
        plain ? null : button("last-change-all", unsure.length === 1 ? "Undo all, I did not write it" : "Undo all, I wrote none of them", true, "all", () => {
          for (const file of unsure) also.add(file.path);
          void applyUndo(st, false);
        }),
        plain || !someSure ? null : button("last-change-sure", "Only what Eva is sure of", false, "sure", () => {
          also.clear();
          void applyUndo(st, false);
        }),
        plain || unsure.length < 2 ? null : button("last-change-choose", "Choose files", false, "choose", () => {
          also.clear();
          st.question.choosing = true;
          draw(st, "unsure-all");
        }),
        !plain ? null : el("button", {
          id: "last-change-confirm",
          class: "btn primary last-change-btn",
          type: "button",
          text: "Undo it",
          disabled: busy || nothingChosen,
          attrs: {
            title: busy ? BUSY_TITLE : nothingChosen ? "Choose what goes back." : null,
            "aria-describedby": chooseHint ? "last-change-choose-hint" : null,
            "data-lc-focus": "confirm",
            "aria-busy": st.inflight ? "true" : null,
          },
          on: { click: () => void applyUndo(st, false) },
        }),
        el("button", {
          id: "last-change-keep",
          class: "btn last-change-btn",
          type: "button",
          text: "Keep the change",
          disabled: busy,
          attrs: { ...busyAttr, "data-lc-focus": "keep" },
          on: { click: () => closeQuestion(st) },
        }),
      ]
    : [
        el("button", {
          id: "last-change-close",
          class: "btn last-change-btn",
          type: "button",
          text: "Close",
          attrs: { "data-lc-focus": "close" },
          on: { click: () => closeQuestion(st) },
        }),
      ];

  return el(
    "div",
    {
      class: "last-change-box",
      attrs: { role: "group", "aria-label": title },
      on: {
        keydown: (ev) => {
          if (ev.key === "Escape") {
            ev.preventDefault();
            closeQuestion(st);
          }
        },
      },
    },
    el("p", { class: "last-change-box-title", text: title }),
    hasChoice && look.rounds > 1
      ? el("p", { class: "last-change-box-foot", text: "Eva worked on this job in " + look.rounds + " rounds, because its check failed. All of them go back together." })
      : null,
    list,
    unsureBox,
    missed,
    cmds.length
      ? el("p", {
          class: "last-change-cmds",
          text: "Eva also ran: " + cmds.join(", ") + ". If that did more than change these files, it stays.",
        })
      : null,
    later.length ? el("p", { class: "last-change-cmds", text: "Later commands ran, and what they did stays: " + later.join(", ") }) : null,
    chooseHint,
    el("div", { class: "last-change-acts" }, ...actions),
    hasChoice ? el("p", { class: "last-change-box-foot", text: "You can put it back with Redo." }) : null,
  );
}

function buildButtons(st) {
  const ch = st.change;
  const busy = isBusy(st);
  const busyAttr = { title: busy ? BUSY_TITLE : null };
  const seeBtn = el("button", {
    id: "last-change-see",
    class: "btn last-change-btn",
    type: "button",
    text: st.openLines ? "Hide change" : "See change",
    disabled: busy,
    attrs: {
      ...busyAttr,
      "aria-expanded": String(Boolean(st.openLines)),
      "data-lc-focus": "see",
      "aria-busy": st.loadingLines ? "true" : null,
    },
    on: { click: () => void toggleLines(st) },
  });

  if (ch.undone) {
    const redoIcon = icon("reset");
    redoIcon.classList.add("last-change-redo-icon");
    const redoBtn = el(
      "button",
      {
        id: "last-change-redo",
        class: "btn last-change-btn",
        type: "button",
        disabled: busy,
        attrs: { ...busyAttr, "data-lc-focus": "redo", "aria-busy": st.inflight ? "true" : null },
        on: { click: () => void applyUndo(st, true) },
      },
      redoIcon,
      "Redo",
    );
    return el("div", { class: "last-change-acts" }, seeBtn, redoBtn);
  }

  const undoBtn = el(
    "button",
    {
      id: "last-change-undo",
      class: "btn last-change-btn",
      type: "button",
      disabled: busy,
      attrs: { ...busyAttr, "data-lc-focus": "undo", "aria-busy": st.inflight ? "true" : null },
      on: { click: () => void lookUndo(st) },
    },
    icon("reset"),
    "Undo",
  );
  return el("div", { class: "last-change-acts" }, seeBtn, undoBtn);
}

function buildStayedList(st) {
  const ch = st.change;
  const stayed = stayedOf(ch);
  const partly = partlyOf(ch);
  const items = [...stayed.map(staySentence), ...partly.map(partlyDoneSentence)];
  const counts = undoCounts(ch);
  const totalSpecial = ch.undone && counts.hasServer ? Math.max(items.length, counts.left + counts.partly) : items.length;
  if (!totalSpecial) return null;
  const shown = items.slice(0, MAX_PREVIEW_FILES);
  const extra = Math.max(0, totalSpecial - shown.length);
  const list = el("ul", { class: "last-change-stayed" });
  for (const text of shown) list.append(el("li", { text }));
  if (extra > 0) list.append(el("li", { text: "and " + plural(extra, "more file", "more files") }));
  return list;
}

function focusOrder(target) {
  if (target === "unsure-all" || (target && target.startsWith("unsure:"))) {
    return [target, "confirm", "keep", "close", "undo", "redo", "see"];
  }
  if (target === "confirm") return ["confirm", "unsure-all", "unsure:0", "keep", "close", "undo", "redo", "see"];
  if (target === "close") return ["close", "undo", "redo", "see"];
  if (target === "keep") return ["keep", "undo", "redo", "see"];
  if (target === "redo") return ["redo", "undo", "see"];
  if (target === "undo") return ["undo", "redo", "confirm", "close", "see"];
  if (target === "see") return ["see", "undo", "redo"];
  return ["undo", "redo", "confirm", "close", "see"];
}

function draw(st, focusTarget = "") {
  const prevEl = typeof document !== "undefined" ? document.activeElement : null;
  const inside = Boolean(prevEl && st.node.contains(prevEl));
  const prevKey = inside ? prevEl.getAttribute("data-lc-focus") || "" : "";
  const prevDiffScroll = st.node.querySelector(".last-change-diff")?.scrollTop || 0;
  const prevUnsureScroll = st.node.querySelector(".last-change-unsure-list")?.scrollTop || 0;

  if (!st.change || st.change.working) {
    st.node.hidden = true;
    st.node.replaceChildren();
    return;
  }

  st.node.hidden = false;
  const parts = [];
  if (st.openLines) parts.push(buildDiff(st));
  parts.push(buildStatusLine(st));
  const stayed = buildStayedList(st);
  if (stayed) parts.push(stayed);
  const missed = buildMissedList(missedOf(st.change));
  if (missed) parts.push(missed);
  parts.push(st.question ? buildQuestionBox(st) : buildButtons(st));

  const visibleNote = Boolean(st.sentence);
  const statusText = st.sentence || st.spoken || "";
  parts.push(
    el("p", {
      class: visibleNote ? "last-change-note" : "last-change-note sr-only",
      text: statusText,
      attrs: { role: "status", "aria-live": "polite" },
    }),
  );

  st.node.replaceChildren(...parts);

  if (prevDiffScroll) {
    const diff = st.node.querySelector(".last-change-diff");
    if (diff) diff.scrollTop = prevDiffScroll;
  }
  if (prevUnsureScroll) {
    const ulist = st.node.querySelector(".last-change-unsure-list");
    if (ulist) ulist.scrollTop = prevUnsureScroll;
  }

  const want = focusTarget || (inside ? prevKey : "");
  if (want && st.node.isConnected) {
    for (const key of focusOrder(want)) {
      const target = st.node.querySelector('[data-lc-focus="' + key + '"]');
      if (target && !target.disabled) {
        target.focus({ preventScroll: true });
        break;
      }
    }
  }
}

function isLastCard(node) {
  const thread = node.closest(".chat-thread");
  if (thread) {
    const msgs = thread.querySelectorAll(".chat-msg");
    const last = msgs.length ? msgs[msgs.length - 1] : null;
    if (!last) return true;
    const own = node.closest(".chat-msg") || node;
    return own === last || !(own.compareDocumentPosition(last) & Node.DOCUMENT_POSITION_FOLLOWING);
  }
  const timeline = node.closest(".work-timeline");
  if (timeline) {
    let cur = node.nextElementSibling;
    while (cur) {
      if (!cur.matches(".next-steps")) return false;
      cur = cur.nextElementSibling;
    }
    return true;
  }
  return false;
}

/** Keeps the Done line and its buttons wholly visible above the message box and Latest button. */
function revealAfterOpen(st) {
  if (typeof document === "undefined" || !st.node.isConnected) return;
  const run = () => {
    if (!st.node.isConnected || !st.openLines) return;
    const scroller = st.node.closest("#view-host") || document.scrollingElement;
    if (!scroller) return;
    if (isLastCard(st.node)) {
      scroller.scrollTop = scroller.scrollHeight;
      scroller.dispatchEvent(new Event("scroll"));
      return;
    }
    const line = st.node.querySelector(".last-change-line");
    const acts = st.node.querySelector(".last-change-acts");
    if (!line || !acts) return;
    const sRect = scroller.getBoundingClientRect ? scroller.getBoundingClientRect() : { top: 0, bottom: window.innerHeight };
    const composer = document.querySelector(".chat-composer-wrap, .work-composer");
    const cRect = composer && composer.getBoundingClientRect().height > 0 ? composer.getBoundingClientRect() : null;
    let visibleBottom = cRect ? Math.min(sRect.bottom, cRect.top) : sRect.bottom;
    const latest = document.getElementById("chat-jump-latest");
    if (latest && getComputedStyle(latest).display !== "none") {
      visibleBottom -= (latest.getBoundingClientRect().height || 36) + 16;
    }
    const lineRect = line.getBoundingClientRect();
    const actsRect = acts.getBoundingClientRect();
    const targetBottom = Math.max(lineRect.bottom, actsRect.bottom) + 12;
    if (targetBottom > visibleBottom) {
      scroller.scrollTop += targetBottom - visibleBottom;
      if (scroller.scrollHeight - scroller.clientHeight - scroller.scrollTop < 52) {
        scroller.scrollTop = scroller.scrollHeight;
      }
      scroller.dispatchEvent(new Event("scroll"));
    }
  };
  run();
  if (typeof requestAnimationFrame === "function") requestAnimationFrame(run);
}

function mergeRowsIfSame(prev, next, linesId) {
  if (!prev || !next || prev.id !== next.id || linesId !== next.id || hasRows(next) || !hasRows(prev)) return next;
  const byPath = new Map((prev.files || []).map((f) => [f.path, f]));
  const files = (next.files || []).map((f) => {
    const old = byPath.get(f.path);
    return old?.rows ? { ...f, rows: old.rows, more: old.more ?? f.more } : f;
  });
  return { ...next, files };
}

function applyFreshChange(st, raw, { keepSentence = false, busy } = {}) {
  const prev = st.change;
  const next = raw && typeof raw === "object" ? raw : null;
  if (typeof busy === "boolean") st.serverBusy = busy;
  const wasShown = Boolean(prev && !prev.working);
  const nowShown = Boolean(next && !next.working);
  const moved =
    wasShown !== nowShown ||
    (prev?.answer || "") !== (next?.answer || "") ||
    (nowShown && !st.node.isConnected);

  if (!next) {
    st.change = null;
    st.question = null;
    st.openLines = false;
    st.linesId = "";
    if (!keepSentence) {
      st.sentence = "";
      st.sentenceUndone = null;
    }
    st.spoken = "";
    return moved;
  }

  if (next.working) {
    st.question = null;
  }

  if (prev && (prev.id !== next.id || Boolean(prev.undone) !== Boolean(next.undone))) {
    st.question = null;
    st.spoken = "";
    if (prev.id !== next.id) {
      st.linesId = "";
      // The next answer begins with its lines closed, also when those of the last one were open.
      if (!hasRows(next) || prev.answer !== next.answer) st.openLines = false;
      if (!keepSentence) {
        st.sentence = "";
        st.sentenceUndone = null;
      }
    }
  }

  if (st.sentence && st.sentenceUndone !== null && Boolean(next.undone) !== st.sentenceUndone) {
    st.sentence = "";
    st.sentenceUndone = null;
  }

  const merged = mergeRowsIfSame(prev, next, st.linesId);
  if (hasRows(merged)) st.linesId = merged.id || "";
  st.change = merged;
  return moved;
}

function closeQuestion(st) {
  st.question = null;
  st.sentence = "";
  st.sentenceUndone = null;
  draw(st, "undo");
}

async function toggleLines(st) {
  if (isBusy(st) || st.inflight || !st.change) return;
  if (st.openLines) {
    st.openLines = false;
    draw(st, "see");
    return;
  }
  st.openLines = true;
  st.sentence = "";
  st.sentenceUndone = null;
  if (st.linesId === st.change.id && hasRows(st.change)) {
    draw(st, "see");
    revealAfterOpen(st);
    return;
  }
  abortActive();
  st.loadingLines = true;
  st.inflight = true;
  const seq = ++st.reqSeq;
  draw(st, "see");
  try {
    const res = await request(st.base + "/change?lines=true");
    st.loadingLines = false;
    st.inflight = false;
    if (seq !== st.reqSeq || (active && active.key !== st.key) || !st.node.isConnected) return;
    const moved = applyFreshChange(st, res?.change ?? null, { busy: res?.busy });
    draw(st, "see");
    schedulePoll(st);
    if (moved) st.onUpdate?.(true);
    revealAfterOpen(st);
  } catch (err) {
    st.loadingLines = false;
    st.inflight = false;
    if (seq !== st.reqSeq || (active && active.key !== st.key) || !st.node.isConnected) return;
    st.openLines = false;
    if (!err?.status || err.status === 404) {
      const moved = applyFreshChange(st, null, { busy: false });
      draw(st);
      if (moved) st.onUpdate?.(true);
    } else {
      st.sentence = err.message || "Could not load the change.";
      st.sentenceUndone = null;
      draw(st, "see");
    }
  }
}

async function syncAfterConflict(st, sentence, inlineChange, restoreFocus, expectUndone = null) {
  st.question = null;
  st.sentence = sentence;
  st.sentenceUndone = expectUndone;
  st.spoken = "";
  if (inlineChange && typeof inlineChange === "object") {
    applyFreshChange(st, inlineChange, { keepSentence: true });
    draw(st, restoreFocus ? "action" : "");
  }
  await refresh(
    { key: st.key, base: st.base },
    {
      canRefresh: active?.key === st.key ? active.canRefresh : undefined,
      onUpdate: st.onUpdate,
      keepSentence: true,
      focusAfter: restoreFocus ? "action" : "",
    },
  );
  scheduleRecheck(st);
}

async function lookUndo(st) {
  if (isBusy(st) || st.inflight || !st.change) return;
  abortActive();
  st.inflight = true;
  st.sentence = "";
  st.sentenceUndone = null;
  st.spoken = "";
  const changeId = st.change.id;
  const seq = ++st.reqSeq;
  const hadFocus = typeof document !== "undefined" && st.node.contains(document.activeElement);
  try {
    const res = await request(st.base + "/undo", {
      method: "POST",
      body: { look: true, change: changeId },
    });
    st.inflight = false;
    if (seq !== st.reqSeq || !active || active.key !== st.key) return;
    if (res?.already) {
      const msg = res.error || res.message || "This change was already undone.";
      const expectUndone = typeof res?.change?.undone === "boolean" ? res.change.undone : true;
      await syncAfterConflict(st, msg, res.change, hadFocus, expectUndone);
      return;
    }
    if (res?.change) applyFreshChange(st, res.change);
    const look = res || { files: [] };
    st.question = { changeId, look, also: new Set() };
    const rawFiles = Array.isArray(look.files) ? look.files.filter(Boolean) : [];
    // Enter pressed twice must not take back what a person may have written.
    const hasUnsure = rawFiles.some((f) => f.unsure);
    const hasBack = rawFiles.some((f) => !f.unsure && !f.stays);
    const focus = hasUnsure ? "keep" : hasBack ? "confirm" : "close";
    draw(st, focus);
    // The message box stands in front of the end of the page.
    st.node.querySelector(".last-change-box")?.scrollIntoView({ block: "nearest" });
  } catch (err) {
    st.inflight = false;
    if (seq !== st.reqSeq || !active || active.key !== st.key) return;
    if (err?.status === 409 && err?.code === "other_change") {
      await syncAfterConflict(st, err.message || err.serverError || "Another change happened since then.", null, hadFocus);
      return;
    }
    st.sentence = err?.message || err?.serverError || "Could not check this change.";
    st.sentenceUndone = null;
    draw(st, hadFocus ? "undo" : "");
  }
}

async function applyUndo(st, redo) {
  if (isBusy(st) || st.inflight || !st.change) return;
  abortActive();
  stopRecheck();
  st.inflight = true;
  st.sentence = "";
  st.sentenceUndone = null;
  st.spoken = "";
  const changeId = (!redo && st.question?.changeId) || st.change.id;
  const also = !redo && st.question?.also ? [...st.question.also] : [];
  const seq = ++st.reqSeq;
  const hadFocus = typeof document !== "undefined" && st.node.contains(document.activeElement);
  try {
    const body = redo ? { change: changeId, redo: true } : { change: changeId, also };
    const res = await request(st.base + "/undo", { method: "POST", body });
    st.inflight = false;
    if (seq !== st.reqSeq || !active || active.key !== st.key) return;
    if (res?.already) {
      const fallback = redo ? "This change is already back." : "This change was already undone.";
      const expectUndone = typeof res?.change?.undone === "boolean" ? res.change.undone : !redo;
      await syncAfterConflict(st, res.error || res.message || fallback, res.change, hadFocus, expectUndone);
      return;
    }
    st.question = null;
    if (res?.change) {
      applyFreshChange(st, res.change);
    } else if (st.change) {
      st.change = { ...st.change, undone: !redo };
    }
    const stays = (Array.isArray(res?.files) ? res.files : []).filter((f) => f?.stays).map(staySentence);
    const listedStays = stayedOf(st.change).length;
    if (Boolean(st.change?.undone) === redo) {
      st.sentence = ["Nothing was changed.", ...(listedStays ? [] : stays)].join(" ");
      st.sentenceUndone = Boolean(st.change?.undone);
    } else if (redo) {
      st.sentence = listedStays ? "" : stays.join(" ");
      st.sentenceUndone = false;
      st.spoken = "Change put back.";
    } else {
      st.spoken = undoneStatusText(st.change) + ".";
    }
    draw(st, st.change?.undone ? "redo" : "undo");
    // Read GET /change again at once and 1.5 s later so disk state wins across windows.
    void refresh(
      { key: st.key, base: st.base },
      {
        canRefresh: active?.key === st.key ? active.canRefresh : undefined,
        onUpdate: st.onUpdate,
        keepSentence: true,
      },
    );
    scheduleRecheck(st);
  } catch (err) {
    st.inflight = false;
    if (seq !== st.reqSeq || !active || active.key !== st.key) return;
    if (err?.status === 409 && err?.code === "other_change") {
      await syncAfterConflict(st, err.message || err.serverError || "Another change happened since then.", null, hadFocus);
      return;
    }
    st.sentence = err?.message || err?.serverError || (redo ? "Could not redo this change." : "Could not undo this change.");
    st.sentenceUndone = null;
    draw(st, hadFocus ? (redo ? "redo" : "confirm") : "");
  }
}

export function peekChange(place) {
  const norm = normalizePlace(place);
  return norm ? places.get(norm.key)?.change || null : null;
}

export function lastChange(place, { busy, outcome } = {}) {
  const st = entryFor(place);
  if (!st) return null;
  let changed = false;
  if (typeof busy === "boolean" && st.busy !== busy) {
    st.busy = busy;
    changed = true;
  }
  if (typeof outcome === "string" && st.outcome !== outcome) {
    st.outcome = outcome;
    changed = true;
  }
  if (changed || (st.change && !st.change.working && !st.node.childElementCount)) draw(st);
  return st.node;
}

export async function refresh(place, { canRefresh = null, onUpdate = null, keepSentence = false, focusAfter = "" } = {}) {
  bindWindowListeners();
  abortActive();
  const norm = normalizePlace(place);
  if (!norm) {
    stopTimers();
    active = null;
    return null;
  }
  if (active && active.key !== norm.key) stopTimers();
  const st = entryFor(norm);
  if (onUpdate) st.onUpdate = onUpdate;
  active = { key: st.key, place: norm, canRefresh: canRefresh || null, onUpdate: st.onUpdate };
  const seq = ++st.reqSeq;
  const controller = new AbortController();
  activeAbort = controller;
  const path = st.base + "/change" + (st.openLines ? "?lines=true" : "");
  try {
    const res = await request(path, { signal: controller.signal });
    if (activeAbort === controller) activeAbort = null;
    if (seq !== st.reqSeq || !active || active.key !== st.key) return null;
    const moved = applyFreshChange(st, res?.change ?? null, { keepSentence, busy: Boolean(res?.busy) });
    draw(st, focusAfter);
    schedulePoll(st);
    st.onUpdate?.(moved);
    return st.change;
  } catch (err) {
    if (activeAbort === controller) activeAbort = null;
    if (err?.name === "AbortError") return null;
    if (seq !== st.reqSeq || !active || active.key !== st.key) return null;
    // Eva may only be starting again: what was shown stays until she answers.
    if (!err?.status || err.status >= 500) {
      schedulePoll(st);
      return st.change;
    }
    const moved = applyFreshChange(st, null, { keepSentence, busy: false });
    draw(st, focusAfter);
    stopPoll();
    if (moved) st.onUpdate?.(true);
    return null;
  }
}

export function clearLastChanges() {
  stopTimers();
  void refresh(null);
  places.clear();
}

function chatTurnOutcome(question, assistant) {
  if (assistant?.stopped || question?.turn_outcome === "stopped") return "stopped";
  if (
    assistant?.cutOff ||
    assistant?.model_used === "offline-router" ||
    question?.turn_outcome === "failed" ||
    question?.turn_outcome === "interrupted"
  ) {
    return "failed";
  }
  return "";
}

/** Where the last-change node goes in a Chat thread: under the matching assistant message,
 *  below the steps of that turn's question, under the last assistant message when `answer`
 *  is empty, or nowhere. */
export function chatChangeTarget(messages, place) {
  const change = peekChange(place);
  if (!change || change.working || !Array.isArray(messages) || !messages.length) return null;
  const answer = String(change.answer || "").trim();
  if (answer) {
    const assistant = messages.findLast((m) => m && m.sender === "assistant" && m.turn_id === answer);
    if (assistant) {
      const question = messages.findLast((m) => m && m.sender === "user" && m.turn_id === answer);
      return { where: "assistant", msg: assistant, outcome: chatTurnOutcome(question, assistant) };
    }
    const question = messages.findLast((m) => m && m.sender === "user" && m.turn_id === answer);
    if (question) {
      return { where: "question", msg: question, outcome: chatTurnOutcome(question, null) };
    }
    return null;
  }
  const last = messages.findLast((m) => m && m.sender === "assistant");
  if (!last) return null;
  const idx = messages.indexOf(last);
  const prev = idx > 0 && messages[idx - 1]?.sender === "user" ? messages[idx - 1] : null;
  if (prev?.route_engine && prev.route_engine !== "harness" && prev.route_engine !== "eva") return null;
  return { where: "assistant", msg: last, outcome: chatTurnOutcome(prev, last) };
}

/** Mounts or moves the chat change node in place without rebuilding existing message elements. */
export function mountChatChange(messages, place, { busy = false } = {}) {
  const thread = typeof document !== "undefined" ? document.querySelector(".chat-thread") : null;
  if (!thread) return false;
  const st = entryFor(place);
  if (!st) return false;
  const target = chatChangeTarget(messages, place);
  if (!target) {
    if (st.node.isConnected) st.node.remove();
    return true;
  }
  const recovering = Array.isArray(messages) && messages.some((m) => ["running", "checking"].includes(m?.turn_outcome));
  const id = target.msg?.id;
  if (id == null) return false;
  const sel = (target.where === "assistant" ? ".chat-msg.is-assistant" : ".chat-msg.is-user") +
    '[data-message-id="' + String(id).replace(/["\\]/g, "\\$&") + '"]';
  const article = thread.querySelector(sel);
  if (!article) return false;
  const node = lastChange(place, { busy: Boolean(busy || recovering), outcome: target.outcome });
  if (target.where === "assistant") {
    const actions = article.querySelector(":scope > .chat-msg-actions");
    if (actions) {
      if (node.parentNode !== article || node.nextSibling !== actions) article.insertBefore(node, actions);
    } else if (node.parentNode !== article) {
      article.append(node);
    }
    return true;
  }
  let after = article;
  while (after.nextElementSibling?.matches(".chat-turn-status, .chat-turn-steps")) {
    after = after.nextElementSibling;
  }
  if (after.nextSibling !== node) after.after(node);
  return true;
}

/** Tracks where `{ type: "change", key: "change" }` goes while building a Work timeline. */
export function workChangeTracker(events, session) {
  if (!session || session.harness !== "eva") return null;
  const ch = peekChange(workChangePlace(session.id));
  if (!ch || ch.working) return null;
  const answerSeq = Number(ch.answer);
  const firstSeq = Array.isArray(events) && events.length ? Number(events[0].seq) || 0 : Infinity;
  if (!Number.isFinite(answerSeq) || firstSeq > answerSeq + 1) return null;

  let idx = -1;
  let inTurn = false;
  let sawBody = false;
  let sawStop = false;
  let afterTurnEnd = false;
  let outcome = "";

  return {
    onEvent(ev, blocks) {
      const seq = Number(ev?.seq) || 0;
      if (seq <= answerSeq) return;
      const kind = ev.kind || "";
      const p = ev.payload && typeof ev.payload === "object" ? ev.payload : {};
      if (idx < 0) {
        if (kind === "user_message") {
          if (sawBody) {
            idx = Math.max(0, blocks.length - 1);
          } else {
            inTurn = true;
          }
        } else if (kind === "turn_end") {
          idx = blocks.length;
          afterTurnEnd = true;
          const st = String(p.status || "").toLowerCase();
          outcome = st === "aborted" || st === "cancelled" ? "stopped" : st === "error" ? "failed" : "";
        } else {
          inTurn = true;
          sawBody = true;
          if (kind === "status" && String(p.state || "").toLowerCase() === "interrupt_requested") sawStop = true;
          if (kind === "session_status") {
            const st = String(p.status || "").toLowerCase();
            if (st === "failed" || st === "interrupted") outcome = sawStop ? "stopped" : "failed";
          }
        }
      } else if (afterTurnEnd) {
        if (kind === "user_message") {
          afterTurnEnd = false;
        } else if ((kind === "status" && String(p.state || "").toLowerCase() === "sources") || kind === "card") {
          idx = blocks.length;
        }
      }
    },
    finish(blocks) {
      if (idx < 0 && inTurn) idx = blocks.length;
      if (idx >= 0) blocks.splice(idx, 0, { type: "change", key: "change", outcome });
    },
  };
}
