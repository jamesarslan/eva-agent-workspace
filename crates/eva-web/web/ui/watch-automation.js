// Read-only Watch surfaces. The example player has no transport or action
// handlers. Live maps only read the selected source. Replies and approvals
// remain in the corresponding Work session or Run.
import { el, formatDuration, runStateLabel, shortRunTitle } from "./dom.js";
import { customSelect, icon } from "./components.js";
import { fetchLocalFactories, fetchLocalFactory, fetchLocalFactoryGraph, fetchRuns, fetchRunDetail, request } from "./api.js";
import { batchFlow, factoryFlow, helperFlow, phase, replayClock, replayFlow, replayLength, replayPeak, stagedFlow } from "./watch-flow.js";
import { flowIcon, layoutFlow, sketch, station } from "./watch-art.js";

const box = (name, ...children) => el("div", { class: "fa-" + name }, ...children);
const line = (name, text) => el("span", { class: "fa-" + name, text });
const join = (...labels) => labels.filter(Boolean).join(" · ");
const action = (title, click, ...children) => el("button", {
  type: "button", class: "btn sm quiet", title, attrs: { "aria-label": title }, on: { click },
}, ...children);
const reference = (href, label) => el("a", { href, class: "fa-ref" }, label, icon("forward"));
// Keep both ends of a handoff visible, even when either name is long.
// The original names stay in the button's accessible label and details.
function roleLine(node, studio, batch, index) {
  const worker = node.worker !== node.title && node.worker;
  const role = studio ? (!batch || node.run) && worker : node.role || worker || "Step " + (index + 1);
  if (!node.parties && !role) return null;
  const owner = node.parties
    ? box("parties", line("worker", node.parties[0]), " → ", line("worker", node.parties[1]))
    : line("worker", role);
  return box("role", !studio && !node.parties && flowIcon(node.symbol), owner);
}
const rename = (button, text) => {
  button.title = text;
  button.setAttribute("aria-label", text);
};

// Stages snake across rows and branches meet between columns. Prefer the
// nearest aligned button, then the closest branch in the requested direction.
function arrowTarget(steps, from, key) {
  const horizontal = key === "ArrowLeft" || key === "ArrowRight";
  const sign = key === "ArrowLeft" || key === "ArrowUp" ? -1 : 1;
  const centre = n => horizontal ? n.offsetLeft + n.offsetWidth / 2 : n.offsetTop + n.offsetHeight / 2;
  const cross = n => horizontal ? n.offsetTop + n.offsetHeight / 2 : n.offsetLeft + n.offsetWidth / 2;
  const start = centre(from), line = cross(from);
  let best = Infinity, next = from;
  for (const step of steps) {
    const distance = (centre(step) - start) * sign;
    if (distance < 2) continue;
    const score = distance + 2 * Math.abs(cross(step) - line);
    if (score < best) { best = score; next = step; }
  }
  return next;
}

function board(host, { studio = false, stopped = false, onMotion, onSeek, onInspect, onStyle, picker, controls } = {}) {
  let data, selected = "", pinned = false;
  const motion = window.matchMedia("(prefers-reduced-motion: reduce)");
  const sheet = box("sheet");
  sheet.setAttribute("role", "group");
  sheet.setAttribute("aria-label", "Workflow steps");
  const map = action("Map", () => style(false), flowIcon("map"), "Map");
  const workshop = action("Studio", () => style(true), flowIcon("studio"), "Studio");
  const animate = action("Pause animation", () => { stopped = !stopped; onMotion?.(stopped); setMotion(); });
  const switcher = box("switch", map, workshop);
  switcher.setAttribute("role", "group");
  switcher.setAttribute("aria-label", "Display");
  const title = el("h2"), caption = line("caption"), relation = line("relation");
  const background = box("canvas", sheet);
  const ticker = box("ticker");
  if (controls) background.append(controls, ticker);
  const card = box("detail"), list = box("log");
  card.setAttribute("role", "region");
  card.setAttribute("aria-label", "Selected step");
  const logTitle = el("h3", { tabIndex: -1 });
  const follow = action("Follow current step", () => {
    pinned = false;
    select(data.current, false);
    focusStep();
  }, "Follow current");
  const meta = box("meta", caption, relation);
  const header = box("heading", box("name", picker || title, meta), box("display", animate, switcher));
  const history = box("recent", logTitle, list);
  const bottom = box("bottom", card, history);
  const scope = box("scope");
  const root = box("board", header, scope, background, bottom);
  host.replaceChildren(root);

  function setMotion() {
    animate.hidden = !studio || motion.matches;
    root.classList.toggle("fa-still", stopped || motion.matches);
    rename(animate, stopped ? "Resume animation" : "Pause animation");
    animate.replaceChildren(flowIcon(stopped ? "play" : "pause"));
  }
  motion.addEventListener("change", setMotion);
  setMotion();

  function style(value) {
    studio = value;
    setMotion();
    redraw();
    onStyle?.(value);
  }
  function focusStep() {
    const target = sheet.querySelector('[aria-pressed="true"]');
    target?.focus({ preventScroll: true });
    if (data.kind === "batch") target?.scrollIntoView({ block: "nearest", behavior: "instant" });
  }
  const relayout = () => {
    if (!data?.nodes.length) return;
    layoutFlow(sheet, data, studio);
    markRoutes();
  };
  let width = 0;
  const observer = new ResizeObserver(entries => {
    const next = entries[0].contentRect.width;
    if (width !== next) { width = next; relayout(); }
  });
  observer.observe(sheet);
  sheet.addEventListener("keydown", event => {
    if (event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
    const steps = [...sheet.querySelectorAll(".fa-node")];
    if (!steps.includes(event.target)) return;
    const next = event.key === "Home" ? steps[0] : event.key === "End" ? steps.at(-1) :
      ["ArrowRight", "ArrowDown", "ArrowUp", "ArrowLeft"].includes(event.key) ? arrowTarget(steps, event.target, event.key) : null;
    if (!next) return;
    event.preventDefault();
    next.focus();
  });

  function markRoutes() {
    for (const route of sheet.querySelectorAll(".fa-route")) {
      route.classList.toggle("is-selected", route.dataset.to === selected || route.dataset.from === selected);
    }
  }
  function select(id, lock = true) {
    if (!data.nodes.some(n => n.id === id)) return;
    if (lock) { onInspect?.(); pinned = true; }
    selected = id;
    for (const step of sheet.querySelectorAll(".fa-node")) step.setAttribute("aria-pressed", String(step.dataset.step === id));
    markRoutes();
    for (const event of list.children) event.classList.toggle("is-selected", event.dataset.step === id);
    detail();
  }

  function detail() {
    const node = data.nodes.find(n => n.id === selected);
    const batch = data.kind === "batch";
    const action = data.action && !batch && !data.request && data.kind !== "work" && reference(data.action.href, data.action.label);
    if (!node) {
      card.replaceChildren(el("h3", { text: "No stages reported" }), line("note", data.activity));
      if (action) card.append(action);
      return;
    }
    const before = data.links.filter(l => l.to === node.id).map(l => data.nodes.find(n => n.id === l.from));
    const after = data.links.filter(l => l.from === node.id).map(l => data.nodes.find(n => n.id === l.to));
    const previous = data.kind === "example" ? "Depends on" : data.kind === "work" ? "Linked from" : "After";
    const related = (label, relatives) => box("related", line("label", label),
      ...relatives.map(n => el("button", { class: "fa-jump", type: "button", text: n.exchange ? n.worker : n.short || n.title,
        on: { click: () => { select(n.id); focusStep(); } } })));
    const index = data.nodes.indexOf(node);
    const byline = node.worker !== node.title && node.worker;
    const tag = line("flag", node.badge || phase(node.state));
    tag.dataset.state = node.state;
    const identity = box("step-heading", line("count", (index + 1) + " / " + data.nodes.length), tag, line("duration", node.elapsed));
    if (node.elapsed) identity.lastChild.title = data.kind === "work" ? "From start to latest report" : "Time in this step";
    const longTask = batch && node.title.length > 150;
    const desc = box("description", el("h3", { text: longTask ? shortRunTitle(node.title, 130) : node.title }),
      byline && line("owner", byline));
    const notes = node.reason || node.risk ? el("details", { class: "fa-reason" },
      el("summary", { text: "Why this step matters" }),
      ...[node.reason, node.risk].filter(Boolean).map(text => el("p", { text }))) : null;
    const full = longTask && el("details", { class: "fa-reason" },
      el("summary", { text: "Full task" }), el("p", { text: node.title }));
    const disclosure = notes || full;
    if (disclosure) disclosure.open = Boolean(card.querySelector("details[open]") && card.dataset.step === node.id);
    const focused = batch && card.contains(document.activeElement) && document.activeElement;
    card.dataset.step = node.id;
    follow.hidden = !pinned || data.kind === "factory" || data.kind === "example" || !data.current;
    card.replaceChildren(identity, desc);
    if (full) card.append(full);
    const body = node.note || (node.state === "pending" && data.kind === "run" ? "This stage has not started." : "");
    if (body) card.append(el("p", { text: body }));
    if (controls) {
      const event = data.events.find(event => event.id === selected);
      ticker.replaceChildren(el("strong", { text: event?.label || join(node.title, phase(node.state)) }),
        el("span", { text: event?.text || body }));
    }
    if (node.metadata) card.append(line("when", node.metadata));
    if (before.length) card.append(related(node.exchange ? "In reply to" : previous, before));
    if (after.length && (node.exchange || !before.length)) {
      card.append(related(node.exchange ? after.length === 1 ? "Reply" : "Replies" : "Leads to", after));
    }
    if (notes) card.append(notes);
    if (batch && node.run) {
      const params = new URLSearchParams({ view: "automation", run: node.run });
      if (studio) params.set("style", "studio");
      card.append(box("actions", reference("#/runs/" + encodeURIComponent(node.run), "Open run"),
        reference("#/watch-factory?" + params, "Stage map"), follow));
    } else if (action || !follow.hidden) card.append(box("actions", action, follow));
    if (focused) {
      const target = focused === follow ? follow : focused.matches("summary") ? card.querySelector("summary") :
        [...card.querySelectorAll("a, .fa-jump")].find(a => a.href === focused.href && a.textContent === focused.textContent);
      target?.focus({ preventScroll: true });
    }
  }

  function drawLog() {
    logTitle.textContent = data.log;
    const scroll = list.scrollTop;
    // Incoming rows prepend to this list. Follow the event, never the index.
    const focused = list.contains(document.activeElement) && document.activeElement;
    const position = focused && focused.offsetTop;
    const activity = data.events.map(event => {
      const known = data.nodes.some(n => n.id === event.id);
      const entry = el(known ? "button" : "div", {
        type: known ? "button" : undefined, class: "fa-event",
        attrs: { "data-event": event.seq ?? event.seek ?? event.id, "data-step": event.id },
        on: known ? { click: () => {
          if (onSeek) onSeek(event.seek);
          select(event.id);
          focusStep();
        } } : {},
      }, line("stamp", event.stamp), box("message", el("strong", { text: event.label }), el("span", { text: event.text })));
      return entry;
    });
    if (!activity.length) activity.push(line("note", data.empty || "No recent events reported."));
    list.replaceChildren(...activity);
    list.scrollTop = onSeek ? 0 : scroll;
    if (focused) {
      const target = activity.find(item => item.matches("button") && item.dataset.event === focused.dataset.event);
      if (target) list.scrollTop += target.offsetTop - position;
      (target || logTitle).focus({ preventScroll: true });
    }
  }

  function redraw() {
    const focused = sheet.contains(document.activeElement) ? document.activeElement.dataset.step : "";
    map.setAttribute("aria-pressed", String(!studio));
    workshop.setAttribute("aria-pressed", String(studio));
    root.dataset.view = studio ? "studio" : "map";
    root.dataset.source = data.kind;
    sheet.hidden = !data.nodes.length;
    sheet.replaceChildren(...data.nodes.map((node, i) => {
      const badge = node.badge || phase(node.state);
      const owner = node.worker !== node.title && node.worker;
      const label = data.kind === "example" && node.parties
        ? join(node.title, node.parties.join(" is waiting for "), node.elapsed && node.elapsed + " in this step")
        : join(node.short, node.title, owner, badge, node.elapsed);
      const elapsed = line("duration", node.elapsed);
      return el("button", {
        type: "button", class: "fa-node", title: label, attrs: { "aria-label": label,
          "data-step": node.id, "data-state": node.state, "aria-pressed": node.id === selected },
        on: { click: () => {
          select(node.id);
          if (!controls && sheet.clientWidth < 651) card.scrollIntoView({ block: "nearest", behavior: "instant" });
        } },
      }, studio ? station(node.symbol) : sketch(i), roleLine(node, studio, data.kind === "batch", i),
      el("strong", { text: studio && node.short ? (i + 1) + ". " + node.title : node.title }),
      box("progress", line("state", badge), elapsed));
    }));
    relayout();
    if (focused) [...sheet.querySelectorAll(".fa-node")].find(n => n.dataset.step === focused)?.focus({ preventScroll: true });
    select(selected, false);
    if (!data.nodes.length) detail();
  }

  return {
    update(flow, reset = false) {
      if (reset) pinned = false;
      data = flow;
      if (!pinned || !data.nodes.some(n => n.id === selected)) selected = data.current;
      title.textContent = data.title;
      // Requests belong to the run or session, even when inspecting another
      // step. Keep the one review destination above long maps on phones.
      if (data.kind === "work" || data.request) {
        const request = String(data.request);
        if (caption.dataset.request !== request || caption.firstElementChild?.getAttribute("href") !== data.action.href) {
          caption.dataset.request = request;
          caption.replaceChildren(reference(data.action.href, data.action.label));
        }
        relation.textContent = data.kind === "work" ? join(data.caption, data.relation) : data.caption;
      } else {
        delete caption.dataset.request;
        caption.textContent = data.caption;
        relation.textContent = data.relation;
      }
      if (data.kind === "batch") {
        if (!scope.firstElementChild) {
          const activity = line("activity");
          activity.setAttribute("role", "status");
          scope.replaceChildren(activity, reference(data.action.href, data.action.label));
        }
        const activity = scope.firstElementChild;
        if (data.requestedRun) {
          const href = "#/runs/" + encodeURIComponent(data.requestedRun);
          if (activity.firstElementChild?.getAttribute("href") !== href || activity.textContent !== data.activity) {
            activity.replaceChildren(reference(href, data.activity));
          }
        } else if (activity.firstElementChild || activity.textContent !== data.activity) activity.textContent = data.activity;
      } else {
        scope.textContent = data.kind === "factory" || data.kind === "work" ? data.activity : "";
      }
      drawLog();
      redraw();
    },
    stop() {
      motion.removeEventListener("change", setMotion);
      observer.disconnect();
      root.remove();
    },
  };
}

export function mountAgentMap(host, session, events, preferences) {
  let view;
  function update(current, tail) {
    const flow = helperFlow(current, tail);
    host.hidden = !flow;
    if (!flow) { view?.stop(); view = null; return; }
    view ??= board(host, { studio: preferences.studio, stopped: preferences.stopped,
      onStyle: enabled => { preferences.studio = enabled; }, onMotion: paused => { preferences.stopped = paused; } });
    view.update(flow);
  }
  update(session, events);
  return { update, stop: () => view?.stop() };
}

function mountExample(host, { studio, onStyle }) {
  // Start at the pending handoff so the still frame is informative, too.
  let index = replayPeak, preview = true, playing = false, timer;
  const progress = el("input", { type: "range", min: 0, max: replayLength - 1, step: 1,
    attrs: { "aria-label": "Example timeline" }, on: { input: () => seek(Number(progress.value)) } });
  const play = action("Play from start", () => {
    if (playing) return pause();
    if (preview || index === replayLength - 1) index = 0;
    preview = false;
    playing = true;
    draw();
    timer = setInterval(() => {
      if (document.hidden) return pause();
      index++;
      if (index >= replayLength - 1) pause();
      draw();
    }, 3500);
  });
  play.classList.add("fa-play");
  const next = action("Next event", () => seek(index + 1), flowIcon("next"));
  const back = action("Previous event", () => seek(index - 1), flowIcon("previous"));
  const start = action("Return to start", () => seek(0), flowIcon("restart"));
  const position = line("position");
  const controls = box("player", play, back, next, progress, position, start);
  const area = box("area");
  const view = board(area, { studio, onStyle, controls, onSeek: seek, onInspect() { preview = false; pause(); } });
  host.replaceChildren(area, box("also", reference("#/watch-factory?demo=1", "Try steering an example session")));
  function pause() {
    clearInterval(timer);
    playing = false;
    setLabel();
  }
  function setLabel() {
    const label = playing ? "Pause" : preview || index === replayLength - 1 ? "Play from start" : "Play";
    rename(play, label);
    play.replaceChildren(flowIcon(playing ? "pause" : "play"), line("play-label", label));
  }
  function seek(target) {
    if (target < 0 || target >= replayLength || !Number.isInteger(target)) return;
    index = target;
    preview = false;
    pause();
    draw();
  }
  function draw() {
    setLabel();
    progress.value = index;
    progress.setAttribute("aria-valuetext", "Event " + (index + 1) + " of " + replayLength + ", " + replayClock(index));
    position.textContent = replayClock(index) + " / " + replayClock(replayLength - 1);
    back.disabled = start.disabled = index === 0;
    next.disabled = index === replayLength - 1;
    view.update(replayFlow(index), true);
  }
  const visibility = () => { if (document.hidden) pause(); };
  document.addEventListener("visibilitychange", visibility);
  draw();
  return { stop() {
    clearInterval(timer);
    document.removeEventListener("visibilitychange", visibility);
    view.stop();
  } };
}

function choices(runs, factories) {
  const sources = [], lists = [];
  for (const run of runs?.runs || []) {
    if (!run?.id || run.machine) continue;
    sources.push({ value: "run:" + run.id, source: "run", id: run.id, folder: run.repo,
      group: "Staged runs", label: run.title || run.id,
      subtitle: join(runStateLabel(run), run.repo, formatDuration(run.elapsed_s), run.id) });
  }
  for (const f of factories?.factories || []) {
    if (!f?.name || f.machine || !f.folder) continue;
    if (f.batch_supported === true && f.batch && /^[a-zA-Z0-9_-]{1,64}$/.test(f.name) &&
        typeof f.batch.id === "string" && /^[a-zA-Z0-9_-]{1,80}$/.test(f.batch.id)) {
      lists.push({ value: "batch:" + f.name + ":" + f.batch.id, source: "batch", id: f.batch.id,
        name: f.name, folder: f.folder, active: ["running", "stopping"].includes(f.batch.status),
        group: "Task lists", label: f.name + " · Task list", subtitle: f.folder });
    }
    sources.push({ value: "factory:" + f.name, source: "factory", id: f.name, folder: f.folder,
      group: "Factory plans", label: f.name, subtitle: f.folder });
  }
  sources.unshift(...lists.sort((a, b) => Number(b.active) - Number(a.active)));
  const seen = new Set(), duplicate = new Set();
  for (const option of sources) {
    if (seen.has(option.value)) duplicate.add(option.value);
    seen.add(option.value);
  }
  return sources.filter(item => !duplicate.has(item.value) && ![".", ".."].includes(item.id) &&
    (item.source !== "batch" || !duplicate.has("factory:" + item.name)));
}

export function mountAutomation(host, params, remember) {
  const studio = params.style === "studio";
  const onStyle = enabled => remember({ style: enabled ? "studio" : "" });
  // Exit before constructing selectors, refresh timers or data requests.
  if (params.demo === "1") return mountExample(host, { studio, onStyle });

  let report, scope, destroyed = false, timer, pending, view, last, key, sources;
  let wanted = params.batch !== undefined ?
    (params.run === undefined && params.factory ? "batch:" + params.factory + ":" + params.batch : "batch:") :
    params.factory !== undefined ? "factory:" + params.factory :
    params.run !== undefined ? "run:" + params.run : "";
  const pin = option => remember({
    run: option.source === "run" ? option.id : "",
    factory: option.source === "factory" ? option.id : option.name || "",
    batch: option.source === "batch" ? option.id : "",
  });
  const notice = box("notice"), area = box("area"), holder = box("source");
  const loading = box("loading");
  loading.setAttribute("role", "status");
  const reload = action("Refresh automation", () => load(true), icon("refresh"));
  const picker = customSelect({ id: "fa-source", compact: true, ariaLabel: "Task list, staged run or factory plan",
    value: wanted, options: [{ value: "", label: "Loading automation…" }],
    onChange(value) {
      const option = sources?.find(o => o.value === value);
      if (!option) return;
      wanted = value;
      scope = null;
      pin(option);
      reset();
      load(true);
    },
  });
  const chooser = box("chooser", picker, reload);
  notice.setAttribute("role", "status");
  host.replaceChildren(holder, area, notice);

  function reset() {
    view?.stop();
    view = null;
    report = last = key = null;
    holder.replaceChildren(chooser);
  }
  function empty(reason) {
    reset();
    area.replaceChildren(box("empty", el("h2", { text: reason }),
      line("note", "This view shows task lists, staged runs and factory plans on this computer."),
      box("actions", reference("#/watch-factory?view=automation&demo=1", "Explore the example"),
        reference("#/factories", "Open factories"))));
  }
  async function load(refresh) {
    if (destroyed || document.hidden) return;
    clearTimeout(timer);
    pending?.abort();
    pending = new AbortController();
    const { signal } = pending;
    const stale = () => signal.aborted || destroyed;
    const issues = [];
    const list = wanted.startsWith("batch:");
    let interval = list ? 0 : 8000;
    const read = (promise, label) => promise.catch(() => { issues.push(label + " unavailable"); return null; });
    reload.disabled = true;
    try {
      // Fetch the picker catalog on entry or manual refresh. While following a
      // list, only poll its own read-only endpoint, never every run or factory.
      const catalog = refresh || !sources || !list;
      if (catalog) {
        const [runs, factories] = await Promise.all([
          read(fetchRuns("all", 100), "Runs"), read(fetchLocalFactories(), "Factories"),
        ]);
        if (stale()) return;
        if (runs?.available === false) issues.push("Runs unavailable");
        const local = result => !result?.machine || ["local", "all"].includes(result.machine);
        sources = choices(runs?.available !== false && local(runs) ? runs : null,
          local(factories) ? factories : null);
      }
      const options = sources.slice();
      if (!wanted) wanted = (options.find(o => o.active || o.source === "run") || options[0])?.value || "";
      const option = options.find(o => o.value === wanted);
      const changed = scope && option && scope.folder !== option.folder;
      if (!option || changed) options.unshift({ value: "", label: "Choose an automation" });
      const value = option && !changed ? wanted : "";
      const selectable = picker.querySelector(".custom-select-trigger");
      selectable.disabled = !value && options.length < 2;
      if (catalog && !picker.classList.contains("is-open")) picker.setOptions(options, value);
      if (catalog) notice.textContent = issues.join(" · ");
      if (!option || changed) {
        empty(list ? "This task list is unavailable. Check Build for the latest list." :
          wanted ? "This automation is unavailable." : issues.length ? "No automation to show." : "No runs or factory plans yet");
        return;
      }
      scope = option;
      if (!view) {
        loading.replaceChildren(line("note", option.source === "run" ? "Loading run stages…" :
          option.source === "batch" ? "Loading task list…" : "Loading factory plan…"));
        area.replaceChildren(loading);
      }
      let flow;
      if (option.source === "batch") {
        interval = 8000;
        const detail = await request("/api/local/factories/" + encodeURIComponent(option.name) + "/batch",
          { signal, redirect: "error" });
        if (stale()) return;
        interval = 0;
        if (detail?.name !== option.name || detail.machine || detail.batch?.id !== option.id ||
            (detail.folder != null && detail.folder !== scope.folder)) {
          empty("This task list changed. Refresh to choose another.");
          return;
        }
        flow = batchFlow(detail);
        if (flow && ["running", "stopping"].includes(detail.batch.status)) interval = 2000;
      } else if (option.source === "run") {
        const { run } = await fetchRunDetail(option.id, { signal });
        if (stale()) return;
        if (!run || run.id !== option.id || run.machine || (scope.folder && scope.folder !== run.repo)) {
          empty("This run changed. Select it again.");
          return;
        }
        flow = stagedFlow(run);
      } else {
        const detail = await fetchLocalFactory(option.id);
        if (stale()) return;
        if (detail?.recipe?.name !== option.id || detail.recipe.folder !== scope.folder || detail.machine) {
          empty("This factory changed. Select it again.");
          return;
        }
        const cacheKey = JSON.stringify([option.id, scope.folder, detail.recipe_revision, detail.effective_level]);
        if (refresh || !report || cacheKey !== key) {
          const graph = await fetchLocalFactoryGraph(option.id);
          if (stale()) return;
          report = graph;
          key = cacheKey;
        }
        if (report?.name !== option.id || report?.folder !== scope.folder || report.machine) {
          empty("This factory plan changed. Select it again.");
          return;
        }
        flow = factoryFlow(report, detail);
      }
      if (!flow) return empty("The pipeline could not be read.");
      // Pin the first verified source too. A new run can arrive before a
      // reload, and the same address should never open that run instead.
      if (params.run === undefined && params.factory === undefined && params.batch === undefined) pin(option);
      const next = JSON.stringify(flow);
      if (next === last) return;
      last = next;
      view ??= board(area, { studio: params.style === "studio", picker: chooser, onStyle });
      view.update(flow);
    } catch {
      if (!stale()) empty("Could not read this automation.");
    } finally {
      if (!stale()) {
        reload.disabled = false;
        if (interval) timer = setTimeout(() => load(false), interval);
      }
    }
  }
  function visibility() {
    if (document.hidden) {
      clearTimeout(timer);
      pending?.abort();
    } else load(false);
  }
  document.addEventListener("visibilitychange", visibility);
  reset();
  load(true);
  return { stop() {
    destroyed = true;
    pending?.abort();
    clearTimeout(timer);
    view?.stop();
    document.removeEventListener("visibilitychange", visibility);
  } };
}
