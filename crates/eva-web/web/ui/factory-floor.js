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
  const label = metrics[key] + " · " + known.length + " readings · " + range;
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

export function updateResources(host, row, series = []) {
  const sample = row.reading;
  const note = text => el("span", { class: "wf-note", text });
  if (!sample) {
    const reasons = {
      Saved: "Saved sessions have no live readings.",
      Run: "This run has no verified local process.",
      Work: row.data.harness === "eva" ? "Eva shares a process across sessions." :
        row.data.live ? "No local process reading for this session." : "This session is offline.",
    };
    host.replaceChildren(note(reasons[row.source] || "No local process reading."));
    return;
  }
  const time = new Date(sample.time).toLocaleTimeString();
  const process = sample.directInstance ? "Direct process only" :
    sample.processes === 1 ? "1 process" : sample.processes + " processes";
  const values = Object.entries(metrics).map(([key, title]) =>
    el("div", { class: "wf-metric", attrs: { "data-metric": key } },
      note(title), el("strong", { text: readingText(key, sample[key]) }), trend(key, series)));
  const span = series.length > 1 ? Math.round((sample.time - series[0].time) / 1000) : 0;
  // Keep the explanation mounted and keyboard focus intact while polling.
  let readout = host.querySelector(".wf-readout");
  if (!readout || readout.dataset.scope !== (sample.directInstance ? "direct" : "tree")) {
    readout = el("div", { class: "wf-readout" });
    readout.dataset.scope = sample.directInstance ? "direct" : "tree";
    host.replaceChildren(readout, el("details", { class: "wf-explain" },
      el("summary", { text: "How readings work" }),
      note(sample.directInstance ?
        "Windows measures the process Eva started. If it launches another program, that child’s usage is excluded. CPU averages the interval since monitoring began or the previous reading and can exceed 100% across cores. Memory shows the current working set. GPU is unavailable." :
        "Includes the agent and its local child processes. CPU comes from ps and can exceed 100% across cores. Linux reports an average over each process’s lifetime. Memory sums resident sizes and can count shared pages more than once. GPU shows the highest compute use NVIDIA reported for one process on one device. A dash means no reading. Shared model servers and remote usage are excluded.")));
  }
  readout.replaceChildren(el("div", { class: "wf-metrics" }, ...values),
    note("PID " + sample.pid + " · " + process + " · " + time + (span ? " · Last " + span + " s" : "")));
}
