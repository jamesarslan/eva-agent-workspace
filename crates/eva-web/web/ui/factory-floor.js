// The overview and the session list share the same rows. The chart is
// supplementary. Every filter and measurement remains usable without canvas.
import { el } from "./dom.js";
import { readingText } from "./watch-sources.js";

export const states = {
  waiting: "Needs you", active: "Running", paused: "Paused", queued: "Queued",
  idle: "Idle", interrupted: "Interrupted", done: "Done", failed: "Failed", saved: "Saved",
};

export function createFactoryFloor(container, onFilter) {
  const legend = el("div", { class: "wf-legend", attrs: { role: "group", "aria-label": "Filter by session state" } });
  const canvas = el("canvas", { width: 1400, height: 20, attrs: { "aria-hidden": "true" } });
  const ctx = canvas.getContext?.("2d");
  canvas.hidden = !ctx;
  container.replaceChildren(legend, canvas);

  function update(rows, filter) {
    const focused = legend.contains(document.activeElement) ? document.activeElement.dataset.state : null;
    const groups = new Map();
    for (const row of rows) groups.set(row.state, (groups.get(row.state) || 0) + 1);
    const chip = (state, label, count) => el("button", {
      type: "button", class: "wf-key",
      attrs: { "data-state": state, "aria-pressed": state === filter },
      on: { click: () => onFilter(filter === state ? "" : state) },
    }, state ? el("span", { class: "wf-dot" }) : null, label, el("strong", { text: count }));
    const keys = Object.keys(states).filter(k => groups.has(k) || filter === k)
      .map(k => chip(k, states[k], groups.get(k) || 0));
    legend.replaceChildren(chip("", "All", rows.length), ...keys);
    if (focused != null) {
      (Array.from(legend.children).find(b => b.dataset.state === focused) || legend.firstChild)
        .focus({ preventScroll: true });
    }
    if (!ctx) return;
    ctx.clearRect(0, 0, canvas.width, canvas.height);
    let at = 0;
    for (const key of keys) {
      const count = groups.get(key.dataset.state);
      if (!count) continue;
      const end = at + count * canvas.width / rows.length;
      ctx.fillStyle = getComputedStyle(key.firstChild).backgroundColor;
      ctx.fillRect(at, 0, Math.max(1, end - at - (end < canvas.width ? 3 : 0)), canvas.height);
      at = end;
    }
  }

  return { update, destroy: () => container.replaceChildren() };
}

export const metrics = {
  cpu: "CPU",
  memory: "Memory",
  gpu: "GPU",
};

// Keep a small, in-memory history per attached process. A skipped reading,
// a new child, or an inactive browser tab breaks the series.
export function recordSamples(rows, previous) {
  const next = new Map();
  for (const { id, reading } of rows) {
    if (!reading) continue;
    const series = previous.get(id) || [];
    const last = series.at(-1);
    if (last && last.pid === reading.pid && last.directInstance === reading.directInstance &&
      last.workInstance === reading.workInstance && last.platform === reading.platform &&
      reading.time >= last.time && reading.time - last.time < 20000) {
      const history = last.time === reading.time ? series.slice(0, -1) : series;
      next.set(id, [...history.slice(-19), reading]);
    } else next.set(id, [reading]);
  }
  return next;
}

function trend(key, series) {
  const values = series.map(s => s[key]);
  const known = values.filter(Number.isFinite);
  if (known.length < 2 || !Number.isFinite(values.at(-1))) return null;
  const range = [Math.min(...known), Math.max(...known)].map(n => readingText(key, n)).join(" to ");
  const label = metrics[key] + " · " + known.length + " readings · " + range + " · Latest " + readingText(key, values.at(-1));
  const canvas = el("canvas", { width: 240, height: 64, title: label, attrs: { role: "img", "aria-label": label } });
  const ctx = canvas.getContext?.("2d");
  if (!ctx) return null;
  const peak = Math.max(...known, key === "memory" ? 1 : 100);
  const duration = series.at(-1).time - series[0].time;
  if (duration <= 0) return null;
  ctx.strokeStyle = ctx.fillStyle = getComputedStyle(document.documentElement).getPropertyValue("--accent");
  ctx.lineWidth = 3;
  let prev;
  series.forEach((point, index) => {
    if (!Number.isFinite(point[key])) { prev = null; return; }
    const x = 5 + (point.time - series[0].time) / duration * (canvas.width - 10);
    const y = 5 + (1 - point[key] / peak) * (canvas.height - 10);
    if (prev) {
      ctx.beginPath();
      ctx.moveTo(prev.x, prev.y);
      ctx.lineTo(x, y);
      ctx.stroke();
    }
    if (index === series.length - 1 || !prev) {
      ctx.beginPath();
      ctx.arc(x, y, 4, 0, Math.PI * 2);
      ctx.fill();
    }
    prev = { x, y };
  });
  return canvas;
}

function sessionAge(row, time) {
  if (row.source !== "Work") return "";
  const elapsed = Math.floor((time - Date.parse(row.data.created_at)) / 1000);
  if (!Number.isSafeInteger(elapsed) || elapsed < 0) return "";
  const minutes = Math.floor(elapsed / 60);
  const hours = Math.floor(minutes / 60);
  const duration = hours >= 24 ? Math.floor(hours / 24) + "d " + (hours % 24) + "h" :
    hours ? hours + "h " + (minutes % 60) + "m" : minutes ? minutes + "m " + (elapsed % 60) + "s" : elapsed + "s";
  return (row.data.live ? "Session age " : "Session span ") + duration;
}

function childUsage(sample) {
  const children = sample.children;
  if (!children) return "";
  const count = sample.processes - 1;
  const label = count === 1 ? "1 child process included" : count + " child processes included";
  const readings = Object.entries(metrics).filter(([key]) => Number.isFinite(children[key]))
    .map(([key, title]) => title + " " + readingText(key, children[key]));
  return [label, ...readings].join(" · ");
}

function scopeNote(sample) {
  if (sample.directInstance) {
    return "Windows measures the process Eva started. If it launches another program, that child’s usage is excluded. CPU averages the interval since monitoring began or the previous reading and can exceed 100% across cores. Memory shows the current working set. GPU is unavailable.";
  }
  const gpu = sample.platform === "macos" ? "Watch has no per-session GPU reading on macOS." :
    "GPU requires NVIDIA process counters on Linux and shows the highest compute use for one process on one device.";
  const cpu = sample.platform === "macos" ? "" : " Linux reports an average over each process’s lifetime.";
  return "Totals include local child processes. Separately listed agents have their own readings. CPU comes from ps and can exceed 100% across cores." +
    cpu + " Memory sums resident sizes and can count shared pages more than once. " + gpu + " Shared model servers and remote usage are excluded.";
}

export function updateResources(host, row, series = []) {
  const sample = row.reading;
  const note = text => el("span", { class: "wf-note", text });
  if (!sample) {
    const reasons = {
      Saved: "Saved history has no live readings.",
      Run: "This run has no verified local process.",
      Work: row.data.harness === "eva" ? "Eva shares a process across sessions." :
        row.directOnly ? "Windows has no reading for the process Eva started. Child processes are excluded." :
        row.data.live ? "No local process reading for this session." : "This session is offline.",
    };
    const at = row.data.live ? row.checkedAt : row.data.ended_at;
    const age = at && sessionAge(row, Date.parse(at));
    host.replaceChildren(note([age, reasons[row.source] || "No local process reading."].filter(Boolean).join(" · ")));
    return;
  }
  const time = new Date(sample.time).toLocaleTimeString();
  const process = sample.directInstance ? "Direct process only" :
    sample.processes === 1 ? "1 process" : sample.processes + " processes";
  const available = [], absent = [];
  for (const [key, title] of Object.entries(metrics)) {
    if (Number.isFinite(sample[key])) {
      available.push(el("div", { class: "wf-metric", attrs: { "data-metric": key } },
        note(title), el("strong", { text: readingText(key, sample[key]) }), trend(key, series)));
    } else {
      absent.push(el("span", { class: "wf-note wf-metric is-unavailable",
        attrs: { "data-metric": key }, text: title + " · No data" }));
    }
  }
  const span = series.length > 1 ? Math.round((sample.time - series[0].time) / 1000) : 0;
  // Keep the explanation mounted and keyboard focus intact while polling.
  const scope = sample.directInstance ? "direct" : sample.platform || "tree";
  let readout = host.querySelector(".wf-readout");
  if (!readout || readout.dataset.scope !== scope) {
    readout = el("div", { class: "wf-readout" });
    readout.dataset.scope = scope;
    host.replaceChildren(readout, el("details", { class: "wf-explain" },
      el("summary", { text: "How readings work" }),
      el("span", { class: "wf-note wf-sample-time" }),
      el("span", { class: "wf-note wf-child-use" }),
      note(scopeNote(sample)),
      row.source === "Work" ? note("Session age includes idle time. Any OMP estimate covers only the latest reported step. Missing or zero estimates cannot confirm free use.") : null));
  }
  host.querySelector(".wf-sample-time").textContent = "Sampled " + time;
  host.querySelector(".wf-child-use").textContent = childUsage(sample);
  const age = sessionAge(row, sample.time);
  readout.replaceChildren(
    el("div", { class: "wf-sample" }, note("PID " + sample.pid + " · " + process), age ? note(age) : null),
    el("div", { class: "wf-metrics", hidden: !available.length }, ...available),
    el("div", { class: "wf-window" },
      available.length ? note(span ? "Last " + span + " s" : "First reading") : null,
      ...absent));
}
