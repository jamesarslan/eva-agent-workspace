// Built-in watch view. No new credentials, session import, or background jobs.
// A single selection owns its stream. Switching projects discards its draft.
import { el, clear, runPaused, runQueued, runStageState, runStateLabel } from "./dom.js";
import { customSelect } from "./components.js";
import {
  request, fetchWorkSessions, fetchWorkSession, streamWorkSessionEvents,
  sendWorkSessionInput, interruptWorkSession, fetchLocalSessions,
  fetchLocalSessionDetail, fetchRuns, fetchRunDetail,
} from "./api.js";
import { createFactoryFloor, metrics, recordSamples, states, updateResources } from "./factory-floor.js";
import { handoff, relayCard, rehearsal, preference, projectRows, readingText, workLines, advance, examples, exampleStages, inside, belongsToProject, projectForFactory, projectForSession, lastOmpUsage } from "./watch-sources.js";
import { prepareWorkLaunch } from "./view-work.js";

const btn = (text, click, cls = "") => el("button", {
  class: "btn sm " + cls, type: "button", text, on: { click },
});
const link = (text, href) => el("a", { class: "btn sm", href, text });
const box = (cls, ...children) => el("div", { class: "wf-" + cls }, ...children);
const note = text => el("span", { class: "wf-note", text });
const agentName = name => name === "omp" ? "OMP" : name;
const param = encodeURIComponent;
let mounted;

export function stopWatch() {
  mounted?.stop();
  mounted = null;
}

export function mountEmbeddedWatch(container, { projectId = "", sessionId, factoryName = "", factoryFolder = "", onTerminal = null } = {}) {
  const safeTerminal =
    onTerminal ||
    (() => {
      window.location.hash = "#/terminal";
    });
  return mountWatchView(
    container,
    { project: projectId || "", session: sessionId, factory: factoryName || "", factoryFolder },
    { onTerminal: safeTerminal, embedded: true },
  );
}

export function renderWatch(host, params, { onTerminal }) {
  return mountWatchView(host, params, { onTerminal, embedded: false });
}

function mountWatchView(host, params, { onTerminal, embedded = false }) {
  const key = JSON.stringify({ ...params, embedded });
  if (mounted?.key === key && host.contains(mounted.page)) return;
  stopWatch();
  clear(host);
  const demo = params.demo === "1";
  const factory = embedded && Boolean(params.factory);
  let targetSession = !factory && !demo && typeof params.session === "string" ? params.session : null;
  let targetMatches = false;
  let factoryProjectId = params.project || "";
  let project, projects = [], rows = [], visible = [], selected, detail, history = {}, external = {};
  let listAbort, timer, tick, destroyed = false, auto = true, floor;
  let beat = 0, replay = null;
  let revision = 0, selectedId = "", historyFolder = "", explicit = false;
  let suspended = null;
  let stateFilter = "", sortMetric = "", samples = new Map();
  const page = el("div", { class: "view watch-view" + (embedded ? " is-embedded" : "") });
  page.classList.toggle("wf-demo", demo);
  const title = embedded
    ? el("h2", { class: "wf-embedded-title", text: params.factory ? "Factory monitor · " + params.factory : "Live activity monitor" })
    : el("h1", { class: "title", tabindex: -1, text: "Watch factory" });
  const mode = box("mode", link("Live", "#/watch-factory"), link("Demo", "#/watch-factory?demo=1"));
  mode.children[demo ? 1 : 0].setAttribute("aria-current", "page");
  let projectSelectVal = params.project || "";
  const projectControl = customSelect({
    id: "wf-project-picker",
    ariaLabel: "Project folder",
    compact: true,
    value: projectSelectVal,
    options: [{ value: "", label: "Choose a project" }],
    onChange: (val) => {
      if (factory) return;
      projectSelectVal = val;
      targetSession = null;
      if (embedded) {
        load(true);
      } else {
        window.location.hash = "#/watch-factory?project=" + param(val);
      }
    },
  });
  const projectLabel = el("strong", { class: "wf-project-label" });
  const scopeControl = customSelect({
    id: "wf-scope-picker",
    ariaLabel: "Session source",
    compact: true,
    value: "",
    options: [
      { value: "", label: "All sources" },
      { value: "Work", label: "Work" },
      { value: "Run", label: "Staged runs" },
      { value: "Outside", label: "Outside Eva" },
      { value: "Saved", label: "Saved sessions" },
    ],
    onChange: () => {
      stateFilter = "";
      explicit = false;
      paint();
    },
  });
  const projectPicker = {
    get value() { return projectControl.getValue(); },
    set value(v) { projectSelectVal = v || ""; projectControl.setValue(projectSelectVal); },
    set disabled(v) {
      const btn = projectControl.querySelector(".custom-select-trigger");
      if (btn) btn.disabled = Boolean(v);
    },
  };
  const scope = {
    get value() { return scopeControl.getValue(); },
    set value(v) { scopeControl.setValue(v || ""); },
  };
  const filter = el("input", { type: "search", placeholder: "Filter sessions",
    value: factory ? "" : params.factory || "",
    attrs: { "aria-label": "Filter by task, folder, agent or process ID" },
    on: { input: () => { explicit = false; stateFilter = ""; paint(); } },
  });
  const stamp = note(demo ? "Simulation · No real actions" : "Connecting…");
  const status = box("status");
  const folderTools = box("folder-tools");
  const folderInfo = el("details", { class: "wf-location", hidden: true },
    el("summary", {}, "Folder", el("span", { text: " and tools" })), folderTools);
  const heading = box("head", box("name", title, stamp), embedded ? null : mode);
  const list = box("list");
  const screen = box("room");
  const count = box("count");
  const columns = box("columns");
  const inspector = box("inspector");
  const conversation = box("conversation");
  const relay = box("relay-slot");
  const counter = note("");
  const back = btn("‹", () => {
    if (replay) { replay.index--; showExchange(); }
    else { pauseReplay(); beat--; paint(); }
  });
  const forward = btn("›", () => {
    if (replay) { replay.index++; showExchange(); }
    else { pauseReplay(); step(); }
  });
  back.setAttribute("aria-label", "Previous exchange");
  forward.setAttribute("aria-label", "Next exchange");
  conversation.hidden = !demo;
  conversation.append(relay, box("arrows", back, counter, forward,
    demo ? null : btn("End replay", closeExchange)));
  function pauseReplay() { auto = false; pause.textContent = "Play demo"; }
  const showFloor = btn("Hide overview", () => toggleFloor(!floor));
  const refresh = btn("Refresh", () => load(true));
  const prompt = el("textarea", { rows: 2, placeholder: "Describe a task…",
    attrs: { "aria-label": "New task brief", maxlength: 12000 } });
  const launch = btn("Choose agent →", () => {
    if (!project || demo) return;
    prepareWorkLaunch(project.id, prompt.value.trim());
    window.location.hash = "#/work/p/" + param(project.id) + "?launch=1";
  }, "primary");
  const newTask = el("details", { class: "wf-launch" },
    el("summary", { text: "+ New task" }), prompt, box("actions", note("Review the agent and permissions in Work."), launch));
  const pause = btn("Pause demo", () => {
    auto = !auto;
    pause.textContent = auto ? "Pause demo" : "Play demo";
  });
  const bar = demo ? box("bar", el("strong", { text: "Date filter · Sample project" }), pause,
    btn("Next step", () => step()), btn("Reset", resetDemo), showFloor)
    : box("bar", factory ? projectLabel : projectControl, scopeControl, refresh, showFloor, newTask, folderInfo);
  const toolbar = box("toolbar", count, demo ? null : filter);
  const missing = box("keynote", note("A dash means no reading."));
  const roster = box("roster", toolbar, columns, list, demo ? null : missing);
  const grid = box("grid", roster, box("studio", conversation, inspector));
  page.append(heading, bar, status, screen, grid);
  host.append(page);
  mounted = { key, page, stop() {
    destroyed = true;
    revision++;
    clearInterval(tick);
    clearTimeout(timer);
    listAbort?.abort();
    stopDetail();
    floor?.destroy();
    document.removeEventListener("visibilitychange", visibility);
    clear(page);
  } };
  toggleFloor(demo || preference("floor"));
  document.addEventListener("visibilitychange", visibility);
  if (demo) {
    resetDemo();
    tick = setInterval(() => { if (!document.hidden && auto) step(); }, 6500);
  } else {
    projectPicker.disabled = launch.disabled = true;
    load(true);
  }

  function toggleFloor(show) {
    screen.hidden = !show;
    showFloor.textContent = show ? "Hide overview" : "Show overview";
    showFloor.setAttribute("aria-pressed", String(show));
    if (show) {
      floor = createFactoryFloor(screen, state => {
        stateFilter = state;
        explicit = false;
        paint();
      });
      if (rows.length) paint();
      else screen.hidden = true;
    } else {
      floor?.destroy();
      floor = null;
      if (stateFilter) { stateFilter = ""; paint(); }
    }
  }

  function visibility() {
    if (demo) return;
    if (document.hidden) {
      revision++;
      listAbort?.abort();
      clearTimeout(timer);
      suspendDetail();
      samples.clear();
      clear(inspector);
      stamp.textContent = "Paused";
    } else load(true);
  }

  function resetDemo() {
    explicit = false;
    stateFilter = "";
    selectedId = "";
    beat = 0;
    rows = examples();
    auto = true;
    pause.textContent = "Pause demo";
    stopDetail();
    paint();
  }

  function step() {
    if (rows.some(row => row.state === "idle")) { pauseReplay(); return; }
    if (beat >= rehearsal.length - 1) {
      if (auto) { pauseReplay(); return; }
      beat = 0;
    } else beat++;
    if (beat === 3 || beat === 6 || beat === 8) rows.forEach(row => advance(row));
    paint();
  }

  async function load(reloadHistory) {
    if (destroyed || document.hidden || demo) return;
    clearTimeout(timer);
    listAbort?.abort();
    listAbort = new AbortController();
    const signal = listAbort.signal;
    const seq = ++revision;
    const stale = () => seq !== revision || destroyed || signal.aborted;
    refresh.disabled = true;
    try {
      const hub = await fetchWorkSessions({ signal });
      if (stale()) return;
      const all = hub.projects || [];
      projects = all.filter(p => !p.machine && p.shown !== false && p.folder_exists !== false && p.folder);
      const wanted = (embedded ? projectSelectVal : params.project) || project?.id;
      const owner = targetSession !== null ? projectForSession(targetSession, hub.sessions || [], all) : null;
      const next = factory ? projectForFactory(params.factoryFolder, all, factoryProjectId) :
        wanted ? projects.find(p => p.id === wanted) :
        targetSession !== null ? owner :
        projects.find(p => p.needs_you_count) || projects.find(p => p.active_sessions) || projects[0];
      targetMatches = Boolean(owner && owner === next);
      if (factory && next) factoryProjectId = next.id;
      const changed = !next || next.id !== project?.id || next.folder !== project?.folder;
      if (changed || project.sandbox_enabled !== next.sandbox_enabled ||
        !belongsToProject(historyFolder, next, all) ||
        (["Outside", "Saved"].includes(selected?.source) && !belongsToProject(selected.cwd, next, all))) {
        // A newly registered child owns its history, even when hidden. Drop
        // the cached rows and any open transcript before the next network wait.
        suspended = null;
        history = {};
        historyFolder = next?.folder || "";
        reloadHistory = true;
        selectedId = "";
        stateFilter = "";
        samples.clear();
        explicit = !changed;
        rows = [];
        stopDetail();
        if (changed) prompt.value = "";
        clear(status);
        folderInfo.open = false;
        folderInfo.hidden = true;
        paint();
      }
      project = next;
      if (factory) {
        projectLabel.textContent = project?.name || project?.folder || "Project unavailable";
        projectLabel.title = project?.folder || "";
      } else {
        const options = projects.map(p => ({ value: p.id, label: p.name || p.folder }));
        if (!project) options.unshift({ value: "", label: "Choose a project" });
        projectControl.setOptions(options, project?.id || "");
        projectSelectVal = project?.id || "";
        projectPicker.disabled = !projects.length;
      }
      launch.disabled = !project;
      if (!project) {
        status.replaceChildren(note(factory
          ? "This factory needs a matching saved project. Add or restore its folder in Work."
          : targetSession !== null ? "This session has no available project. Open it in Work to check the folder."
          : "Choose a visible project with an existing folder."), link("Manage projects", "#/work"));
        stamp.textContent = "No project selected";
        paint();
        return;
      }
      const issues = [];
      const safe = (promise, label, fallback = {}) => promise.catch(() => {
        issues.push(label + " unavailable");
        return fallback;
      });
      const outside = preference("outside");
      const watch = "/api/local/watch?project=" + param(project.id) + (outside ? "" : "&work_only=true");
      const [runs, processes, files] = await Promise.all([
        safe(fetchRuns("all", 100), "Runs"),
        safe(request(watch, { signal }), outside ? "Local processes" : "Work readings", null),
        reloadHistory || history.folder !== historyFolder || selected?.source === "Saved" ?
          safe(fetchLocalSessions(historyFolder, 24), "History") : history,
      ]);
      if (stale()) return;
      external = processes?.project === project.id && (!processes.folder || processes.folder === project.folder) ?
        processes : {};
      const outsideUnavailable = !processes || external.outside_unavailable;
      if (!outside || outsideUnavailable) external.sessions = [];
      history = files.folder === historyFolder ? files : {};
      if (outsideUnavailable && selected?.source === "Outside") suspendDetail();
      if (external.supported === false) issues.push("Process readings unsupported here");
      if (external.work_process_only) issues.push("Windows measures only the process Eva started for each Work session");
      else if (outside && external.outside_unavailable) issues.push("Outside discovery unavailable");
      if (historyFolder !== project.folder) {
        issues.push("History in " + historyFolder);
      }
      rows = projectRows(project, all, hub, runs, external, history);
      samples = recordSamples(rows, samples);
      if (suspended && (!outsideUnavailable || !suspended.id.startsWith("Outside:"))) {
        if (rows.some(row => row.id === suspended.id)) selectedId = suspended.id;
        else suspended = null;
      }
      stamp.textContent = "Updated " + new Date().toLocaleTimeString();
      const path = project.folder + (project.git_branch ? "  ·  " + project.git_branch : "");
      const locationKey = JSON.stringify([project.id, path, project.sandbox_enabled, outside]);
      if (folderTools.dataset.key !== locationKey) {
        folderTools.dataset.key = locationKey;
        folderTools.replaceChildren(note(path), project.sandbox_enabled ? nullNode() :
          btn("Terminal", () => onTerminal(project.folder)), link("Projects", "#/work"),
          !outside ? note("Outside discovery off in Settings") : nullNode());
      }
      folderInfo.hidden = false;
      clear(status);
      if (issues.length) status.append(note(issues.join(" · ")));
      if (historyFolder !== project.folder) status.append(btn("Project history", () => { historyFolder = project.folder; load(true); }));
      paint();
    } catch (error) {
      if (stale()) return;
      stamp.textContent = "Disconnected";
      folderInfo.hidden = true;
      suspendDetail();
      clear(inspector);
      status.replaceChildren(note(error.message || "Project list unavailable."));
      launch.disabled = true;
      rows = [];
      samples.clear();
      paint();
    } finally {
      if (!stale()) {
        refresh.disabled = false;
        timer = setTimeout(() => load(false), 7000);
      }
    }
  }

  function nullNode() { return document.createDocumentFragment(); }

  function closeExchange() {
    replay = null;
    if (!demo) conversation.hidden = true;
  }

  function showExchange() {
    const { items, index } = replay;
    const item = items[index];
    // Recorded participants need not have an active session today.
    relay.replaceChildren(note("Session replay"), relayCard(item));
    counter.textContent = (index + 1) + " / " + items.length;
    back.disabled = index < 1;
    forward.disabled = index + 1 >= items.length;
    conversation.hidden = false;
  }

  function choose(id) {
    if (replay) closeExchange();
    const row = visible.find(r => r.id === id);
    if (!row) return;
    if (targetSession !== null) {
      targetSession = row.source === "Work" ? row.data.id : null;
      targetMatches = targetSession !== null;
      if (!embedded && window.location.hash.startsWith("#/watch-factory?")) {
        // Keep reload and the address bar on the explicit choice. Avoid
        // remounting the monitor, which would discard filters and samples.
        params.project = project.id;
        if (targetSession !== null) params.session = targetSession;
        else delete params.session;
        window.history.replaceState(window.history.state, "", "#/watch-factory?" + new URLSearchParams(params));
        mounted.key = JSON.stringify({ ...params, embedded });
      }
    }
    suspended = null;
    explicit = true;
    selectedId = id;
    paint();
    const preview = inspector.getBoundingClientRect();
    const table = roster.getBoundingClientRect();
    if (preview.top >= table.bottom || preview.bottom <= table.top) {
      inspector.scrollIntoView({ block: "nearest", behavior: "instant" });
    }
  }

  function drawColumns() {
    if (demo) {
      columns.replaceChildren(note("Session"), note("Stage"), note("State"));
      return;
    }
    const focused = columns.contains(document.activeElement) ? document.activeElement.dataset.metric : "";
    columns.replaceChildren(box("sort-title", note("Session"), note("Sort by")), ...Object.entries(metrics).map(([metric, title]) =>
      el("button", { type: "button", class: "wf-sort", text: title + (sortMetric === metric ? " ↓" : ""),
        attrs: { "aria-pressed": sortMetric === metric, "data-metric": metric,
          title: sortMetric === metric ? "Restore session order" : "Highest " + title + " first" },
        on: { click: () => { sortMetric = sortMetric === metric ? "" : metric; paint(); } },
      })));
    if (focused) Array.from(columns.children).find(n => n.dataset.metric === focused)?.focus({ preventScroll: true });
  }

  function rowButton(row, i) {
    const state = states[row.state];
    const progress = row.progress;
    const subtitle = [agentName(row.harness), !demo && row.source !== row.harness && row.source !== "Saved" && row.source,
      row.source === "Saved" && row.stage,
      progress ? progress.done + "/" + progress.total + " tasks" : row.source === "Run" && row.stage !== state && row.stage,
    ].filter(Boolean).join(" · ");
    const status = el("span", { class: "wf-state" }, el("span", { class: "wf-dot" }), state);
    const title = el("strong", { text: row.label, title: row.label });
    const caption = box("caption", row.duplicateTitle && row.reading ?
      box("same-title", title, note("PID " + row.reading.pid)) : title,
      box("subtitle", note(subtitle), !demo && status),
      progress?.current ? note(progress.current) : null);
    const usage = demo ? [
      el("span", { class: "wf-demo-stage" }, row.stage, el("span", { class: "wf-track", attrs: { "aria-hidden": "true" } },
        ...exampleStages.map((_, n) => el("i", { class: n <= row.step ? "reached" : "" })))),
      status,
    ] : Object.entries(metrics).map(([key, title]) => {
      const value = readingText(key, row.reading?.[key]);
      return el("span", { class: "wf-value", attrs: { "data-metric": key, "aria-label": title + " " +
        (value === "—" ? "unavailable" : value) } }, el("small", { text: title }), value);
    });
    return el("button", { class: "wf-row", type: "button",
      attrs: { "data-row": row.id, "data-state": row.state, "aria-pressed": row.id === selectedId },
      on: { click: () => choose(row.id) } },
      box("identity", demo ? el("span", { class: "wf-number", text: String(i + 1).padStart(2, "0") }) : null,
        caption), ...usage);
  }

  function paint() {
    grid.hidden = !demo && !project;
    newTask.hidden = !project;
    const query = filter.value.trim().toLowerCase();
    const pid = /^pid\s+(\d+)$/.exec(query)?.[1];
    const matches = rows.filter(r => (!scope.value || r.source === scope.value) &&
      (pid ? String(r.reading?.pid) === pid : !query || [r.label, r.harness, r.cwd, r.stage, r.progress?.current, r.reading?.pid]
        .join(" ").toLowerCase().includes(query)));
    const simple = !demo && !filter.value && !stateFilter && !scope.value &&
      (!rows.length || (rows.length === 1 && rows[0].source === "Work"));
    showFloor.hidden = simple;
    screen.hidden = simple || !floor || !matches.length;
    toolbar.hidden = simple && document.activeElement !== filter;
    columns.hidden = simple;
    floor?.update(matches, stateFilter);
    visible = matches.filter(r => !stateFilter || r.state === stateFilter);
    if (sortMetric) visible.sort((a, b) => (b.reading?.[sortMetric] ?? -1) - (a.reading?.[sortMetric] ?? -1));
    let next = visible.find(r => r.id === selectedId);
    // Never open a terminal capture or a saved transcript just because a row appeared.
    if (targetSession !== null) {
      next = targetMatches && visible.find(r => r.source === "Work" && r.data.id === targetSession);
    } else if (!next && !explicit) next = visible.find(r => !["Saved", "Outside"].includes(r.source));
    selected = next;
    selectedId = next?.id || "";
    grid.classList.toggle("is-single", simple && selected?.source === "Work" && toolbar.hidden);
    grid.classList.toggle("is-linked", targetSession !== null);
    missing.hidden = simple || !visible.some(r => !r.reading || Object.keys(metrics).some(key => r.reading[key] == null));
    count.replaceChildren(el("strong", { text: visible.length + (visible.length === 1 ? " session" : " sessions") }));
    drawColumns();
    const focus = list.contains(document.activeElement) ? document.activeElement.dataset.row : null;
    const scroll = list.scrollTop;
    list.replaceChildren(...visible.map((r, i) => rowButton(r, demo ? rows.indexOf(r) : i)));
    if (!visible.length) list.append(box("empty", note(rows.length ? "No matching sessions." : "No sessions found here."),
      rows.length ? btn("Clear filters", () => {
        stateFilter = filter.value = scope.value = "";
        explicit = false;
        paint();
      }) : null));
    list.scrollTop = scroll;
    if (focus) Array.from(list.children).find(n => n.dataset.row === focus)?.focus({ preventScroll: true });
    if (demo) {
      const [a, b, kind, text] = rehearsal[beat];
      const roles = ["Builder", "Advisor", "Tester", "Design", "Preview", "Writer"];
      const paused = [rows[a], rows[b]].some(r => r.state === "idle");
      const name = i => "0" + (i + 1) + " " + roles[i];
      relay.replaceChildren(relayCard(paused ? { from: "Paused", kind: "activity", text: "Resume the paused task to continue." }
        : { from: name(a), to: name(b), kind, text }));
      counter.textContent = (beat + 1) + " / " + rehearsal.length;
      back.disabled = beat === 0;
      forward.disabled = paused;
    }
    if (!selected) {
      stopDetail();
      if (targetSession !== null && project) {
        inspector.replaceChildren(box("empty", el("strong", { text: "Session unavailable in this view" }),
          note("Check the project and filters, or choose another session.")));
        return;
      }
      inspector.replaceChildren(box("empty", el("strong", { text: visible.length ? "Choose a session" : "No activity in view" }),
        note(visible.length ? "Select a session to see recent activity." :
          rows.length ? "Try another filter." : "Try the example or start a task in Work."),
        !rows.length && !demo ? link("Try demo", "#/watch-factory?demo=1") : null));
      return;
    }
    const identity = [selected.id, selected.data?.live, selected.data?.status, selected.data?.can_control,
      selected.data?.can_preview, selected.data?.pending_approvals_count, selected.data?.pending_questions_count,
      selected.source === "Saved" ? selected.data.updated : "", project?.sandbox_enabled, selected.cwd].join("|");
    if (detail?.identity !== identity) openDetail(selected, identity);
    if (detail.heading.textContent !== selected.label) detail.heading.textContent = selected.label;
    if (!demo) updateResources(detail.resources, selected, samples.get(selectedId));
    if (demo) renderExample(selected);
    else if (selected.source === "Run") readRun(selected, detail);
  }

  function suspendDetail() {
    if (detail) {
      suspended = { id: detail.id, key: detail.key, draft: draftOf(detail) };
      stopDetail();
    }
  }

  // Never recover text which may already be on its way to a terminal.
  function draftOf(d) {
    return d.submitting ? "" : d.input?.value ?? d.draft ?? "";
  }

  function stopDetail() {
    if (!detail) return;
    if (replay) closeExchange();
    detail.abort.abort();
    clearTimeout(detail.retry);
    cancelAnimationFrame(detail.frame);
    detail = null;
  }

  function openDetail(row, identity) {
    const key = JSON.stringify([project?.id, project?.folder, project?.sandbox_enabled, row.id, row.cwd]);
    const draft = detail?.key === key ? draftOf(detail) : suspended?.key === key ? suspended.draft : "";
    suspended = null;
    stopDetail();
    const d = detail = { id: row.id, key, identity, abort: new AbortController(), draft,
      heading: el("strong", { text: row.label }),
      text: box("lines"), tools: box("actions"), meta: note(""), stages: box("stages"), resources: box("resources"), usage: note(""),
      feedback: el("span", { class: "wf-note", attrs: { role: "status" } }) };
    d.text.tabIndex = 0;
    d.text.setAttribute("aria-label", "Recent activity");
    inspector.replaceChildren(
      box("summary", box("head", d.heading, d.meta),
        demo ? nullNode() : d.resources, d.usage, d.stages),
      box("activity", d.text, d.tools, d.feedback));
    d.meta.textContent = agentName(row.harness) + " · " + (row.source === "Work" ? states[row.state] : row.stage);
    if (row.source === "Outside") readOutside(row, d);
    if (row.source === "Saved") readSaved(row, d);
    if (row.source === "Work") readWork(row, d);
    if (row.source === "Run") d.tools.append(link("Open run →", "#/runs/" + param(row.data.id)));
  }

  function lines(d, items) {
    const pinned = d.text.scrollHeight - d.text.scrollTop - d.text.clientHeight < 28;
    d.text.replaceChildren(...items.map(item => item.relay ? relayCard(item.relay) : box("line", el("b", { text: item.name }), el("span", { text: item.text }))));
    if (!items.length) d.text.append(note("No recent activity."));
    if (pinned) d.text.scrollTop = d.text.scrollHeight;
  }

  function stages(d, items) {
    d.stages.replaceChildren(...items.map(s => el("span", { text: s.title,
      attrs: { "data-state": s.state, title: s.state } })));
  }

  function renderExample(row) {
    const d = detail;
    d.meta.textContent = row.harness + " · " + states[row.state];
    stages(d, exampleStages.map((title, i) => ({ title,
      state: i < row.step || row.state === "done" ? "done" : i === row.step ? row.state : "next" })));
    lines(d, row.lines);
    if (d.state === row.state) return;
    d.state = row.state;
    const value = d.input?.value;
    clear(d.tools);
    const act = action => { advance(row, action); paint(); };
    if (row.state === "active") composer(d, ["Steer", "Interrupt"], (action, text) => {
      if (action === "interrupt") pauseReplay();
      advance(row, action, text); paint();
    });
    if (row.state === "waiting") d.tools.append(note("Review checkpoint"), btn("Approve example", () => act("approve"), "primary"));
    if (row.state === "idle") d.tools.append(btn("Resume example", () => act("resume")));
    if (row.state === "done") d.tools.append(note("Simulation complete. No changes were made."));
    if (value && d.input) d.input.value = value;
  }

  async function readRun(row, d) {
    if (d.busy) return;
    d.busy = true;
    try {
      const { run } = await fetchRunDetail(row.data.id);
      if (detail !== d) return;
      const waiting = runPaused(run) || runQueued(run);
      d.meta.textContent = [run.harness, !waiting && run.stage?.title, runStateLabel(run)].filter(Boolean).join(" · ");
      const timeline = (run.timeline || []).map(step => ({ ...step, state: runStageState(run, step.state) }));
      stages(d, timeline);
      const live = waiting ? null : run.live;
      const activity = (live?.recent || []).map(s => ({ name: "Step", text: s.line }));
      if (live?.line) activity.push({ name: live.stalled ? "Quiet" : "Now", text: live.line });
      lines(d, activity.length ? activity : timeline.filter(s => !["pending", "next", "upcoming"].includes(s.state))
        .map(s => ({ name: s.title, text: s.state })));
    } catch { if (d === detail) d.meta.textContent = "Timeline unavailable"; }
    finally { d.busy = false; }
  }

  async function readWork(row, d) {
    const id = row.data.id;
    const signal = d.abort.signal;
    const open = link("Open in Work →", "#/work/s/" + param(id));
    d.tools.append(open);
    try {
      const session = await fetchWorkSession(id, { tail: 80, signal });
      if (detail !== d) return;
      const s = session.session;
      if (s?.id !== id || s.cwd !== row.cwd || (s.project_id || "") !== (row.data.project_id || "") ||
          (session.events || []).some(e => e.session_id && e.session_id !== id)) {
        d.meta.textContent = "Session changed";
        d.tools.replaceChildren();
        d.usage.textContent = "";
        clear(d.text);
        return;
      }
      const events = (session.events || []).slice();
      const todo = items => {
        if (!Array.isArray(items)) return;
        stages(d, items.slice(0, 10).map(i => ({
          title: i.title || i.phase || "Task",
          state: i.status === "completed" ? "done" : i.status === "in_progress" ? "active" : i.status,
        })));
      };
      todo(session.todos);
      const replayButton = btn("Replay exchange", () => {
        if (detail !== d || !d.exchanges?.length) return;
        replay = { items: d.exchanges.slice(), index: d.exchanges.length - 1 };
        showExchange();
        conversation.scrollIntoView({ block: "nearest" });
      });
      replayButton.hidden = true;
      d.tools.append(replayButton);
      const update = () => {
        lines(d, workLines(events));
        if (s.harness === "omp") d.usage.textContent = lastOmpUsage(events);
        d.exchanges = events.filter(e => e.kind === "status").map(e => handoff(e.payload))
          .filter(h => h?.from && h.to && h.kind !== "activity");
        replayButton.hidden = !d.exchanges.length;
      };
      update();
      if (!s?.live) return;
      const busy = ["running", "starting", "needs_you"].includes(s.status);
      const pending = session.pending_approvals?.length || session.pending_questions?.length ||
        s.pending_approvals_count || s.pending_questions_count || s.status === "needs_you";
      const actions = [];
      if (pending) open.textContent = "Review in Work →";
      else if (!busy) actions.push("Send");
      else {
        if (s.capabilities?.queue !== false) actions.push("Queue");
        if (s.capabilities?.steer) actions.push("Steer");
      }
      if (busy && s.capabilities?.interrupt !== false) actions.push("Interrupt");
      if (actions.length && !d.input) composer(d, actions, (mode, message) =>
        mode === "interrupt" ? interruptWorkSession(id) : sendWorkSessionInput(id, { mode, message }));
      let last = Number(session.events_last_seq) || Number(events.at(-1)?.seq) || 0;
      await streamWorkSessionEvents(id, {
        after: last, signal,
        onOpen: () => { if (d === detail) d.meta.textContent = agentName(row.harness) + " · " + states[row.state] + " · Live"; },
        onEvent: ev => {
          if (d !== detail || !ev || (ev.session_id && ev.session_id !== id)) return;
          const seq = Number(ev.seq);
          if (!Number.isSafeInteger(seq) || seq <= 0) return;
          if (seq <= last) {
            // A complete message replaces the run of deltas at the first sequence.
            if (ev.kind !== "assistant_text") return;
            const i = events.findIndex(e => e.seq === seq && e.kind === "text_delta");
            if (i < 0) return;
            let j = i + 1;
            while (events[j]?.kind === "text_delta") j++;
            events.splice(i, j - i, ev);
          } else {
            last = seq;
            events.push(ev);
            if (events.length > 300) events.splice(0, 60);
          }
          if (ev.kind === "todo_update") todo(ev.payload?.items);
          if (["session_status", "approval_request", "question"].includes(ev.kind)) {
            if (ev.kind !== "session_status" || ev.payload?.status !== s.status) {
              d.draft = draftOf(d);
              d.input = null;
              d.tools.replaceChildren(open);
              d.identity = "";
              clearTimeout(timer);
              timer = setTimeout(() => load(false), 120);
            }
          }
          if (!d.frame) d.frame = requestAnimationFrame(() => { d.frame = 0; if (detail === d) update(); });
        },
      });
    } catch (error) {
      if (d !== detail) return;
      if ([401, 403, 404].includes(error.status)) {
        d.tools.replaceChildren(open);
        d.meta.textContent = "Stream unavailable";
        clear(d.text);
        return;
      }
    }
    if (detail !== d) return;
    d.meta.textContent = "Reconnecting…";
    d.draft = draftOf(d);
    d.input = null;
    d.tools.replaceChildren(open);
    d.retry = setTimeout(() => readWork(row, d), 3000);
  }

  async function readSaved(row, d) {
    try {
      const file = await fetchLocalSessionDetail(row.data.id, { folder: row.cwd, limit: 16 });
      if (detail !== d) return;
      if ((file.id != null && file.id !== row.data.id) ||
        (file.folder != null && file.folder !== row.cwd) || row.cwd !== historyFolder) {
        d.meta.textContent = "History changed";
        return;
      }
      lines(d, (file.turns || []).map(t => ({ name: t.speaker, text: t.text })));
      const cmd = file.command || "";
      // Only offer the server-generated resume form. Never execute it on selection.
      if (!project.sandbox_enabled && /^(omp --resume|pi --session|claude --resume|codex resume|opencode --session) /.test(cmd)
        && !/[\x00-\x1f\x7f\u2028\u2029\u202a-\u202e\u2066-\u2069]/.test(cmd)) {
        d.tools.append(note("Check that the original session has stopped before resuming."),
          btn("Review resume command", () => {
            if (detail === d && !project.sandbox_enabled && row.cwd === historyFolder) onTerminal(row.cwd, cmd);
          }));
      }
    } catch { if (detail === d) d.meta.textContent = "History unavailable"; }
  }

  async function readOutside(row, d) {
    const proc = row.data;
    const cwd = proc.cwd;
    const target = project.id;
    const query = new URLSearchParams({ project: target, id: proc.id });
    const preview = () => request("/api/local/watch/terminal?" + query, { signal: d.abort.signal });
    d.tools.append(note(cwd));
    if (proc.reason) d.tools.append(note(proc.reason));
    if (!project.sandbox_enabled && inside(cwd, project.folder)) {
      d.tools.append(btn("Find saved sessions here", () => {
        historyFolder = cwd;
        filter.value = "";
        stateFilter = "";
        scope.value = "Saved";
        explicit = false;
        load(true);
      }));
    }
    if (!proc.can_preview) {
      d.text.append(note("Process detected. Eva has no verified terminal for this agent."));
      return;
    }
    const pre = el("pre");
    d.text.append(pre);
    async function read() {
      try {
        const data = await preview();
        if (detail !== d) return;
        const pinned = d.text.scrollHeight - d.text.scrollTop - d.text.clientHeight < 28;
        pre.textContent = data.text || "Waiting for output…";
        if (pinned) d.text.scrollTop = d.text.scrollHeight;
        if (proc.can_control && data.can_control && !d.input) {
          d.tools.append(note("Shared pane. Send types the prompt and presses Enter. Check the screen first."));
          composer(d, ["Send", "Interrupt"], (action, text) =>
            request("/api/local/watch/control", { method: "POST",
              body: { project: target, id: proc.id, action, ...(action === "send" ? { text } : {}) } }));
        }
        if (d.input && !data.can_control) throw new Error();
        d.retry = setTimeout(read, 2200);
      } catch (error) {
        if (detail !== d) return;
        const retry = !error.status || error.status === 429 || error.status >= 500;
        d.draft = retry ? draftOf(d) : "";
        d.input = null;
        clear(d.tools);
        clear(d.text);
        clear(d.feedback);
        if (retry) d.identity = "";
        d.meta.textContent = retry ? "Reconnecting…" : "Pane changed or unavailable";
        d.tools.append(btn("Check again", () => { d.identity = ""; load(false); }));
      }
    }
    if (!project.sandbox_enabled && /^%\d+$/.test(proc.pane)) {
      d.tools.append(btn("Review tmux attach", async () => {
        try {
          await preview();
          if (detail === d && !project.sandbox_enabled) onTerminal(cwd, "tmux attach-session -f ignore-size -t " + proc.pane);
        } catch { if (d === detail) d.meta.textContent = "Pane unavailable"; }
      }), note("Attaching shares the full tmux session."));
    }
    read();
  }

  function composer(d, actions, run) {
    const field = d.input = el("input", { type: "text", maxLength: 2000, autocomplete: "off",
      placeholder: demo ? "Try a direction…" : "Prompt this agent…", value: d.draft || "",
      attrs: { "aria-label": "Prompt this agent" },
    });
    const form = el("form", { class: "wf-composer" });
    if (actions.some(a => a !== "Interrupt")) form.append(field);
    let sending = false, confirming = false;
    async function submit(action, button) {
      if (sending || detail !== d || document.hidden) return;
      const interrupt = action === "Interrupt";
      const text = interrupt ? "" : field.value.trim();
      if (!interrupt && !text) { field.focus(); return; }
      if (interrupt && !confirming) {
        confirming = true;
        button.textContent = "Confirm interrupt";
        setTimeout(() => { confirming = false; button.textContent = action; }, 3500);
        return;
      }
      sending = true;
      d.submitting = !interrupt;
      for (const control of form.elements) control.disabled = true;
      try {
        await run(action.toLowerCase(), text);
        if (detail !== d) return;
        if (!interrupt) d.draft = field.value = "";
        d.feedback.textContent = demo ? "" : interrupt ? "Interrupt requested. Waiting for the agent." :
          action === "Queue" ? "Queued." : "Prompt submitted.";
        if (!demo) load(false);
      } catch (error) {
        if (detail === d) d.feedback.textContent = error.message || "Request failed. Check the session.";
      } finally {
        sending = false;
        d.submitting = false;
        confirming = false;
        button.textContent = action;
        for (const control of form.elements) control.disabled = false;
      }
    }
    for (const action of actions) {
      const button = btn(action, () => submit(action, button), action === "Interrupt" ? "wf-stop" :
        action === actions[0] ? "primary" : "");
      form.append(button);
    }
    form.addEventListener("submit", ev => {
      ev.preventDefault();
      if (actions[0] !== "Interrupt") submit(actions[0], form.querySelector("button"));
    });
    d.tools.append(form);
  }
}
