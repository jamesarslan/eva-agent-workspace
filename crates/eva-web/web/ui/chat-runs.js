// Follow only launches identified by the daemon. Two jobs can have the same title and folder.
import { currentSessionRevision, fetchRunDetail } from "./api.js";
import { icon } from "./components.js";
import { el } from "./dom.js";

function runId(run) {
  const id = run?.run_id;
  return typeof id === "string" && /^run-[a-zA-Z0-9_-]{5,76}$/.test(id) ? id : "";
}

export function runHref(run) {
  const id = runId(run);
  return id ? "#/runs/" + id : "#/runs";
}

function describe(run) {
  const ongoing = run.state === "running" || run.state === "waiting";
  const percent = run.state === "running" && Number.isFinite(run.progress_pct)
    ? Math.max(0, Math.min(100, Math.round(run.progress_pct))) + "%" : "";
  return [run.state_label || "Open run", ongoing && run.stage_title, percent].filter(Boolean).join(" · ");
}

// A launch and its completion can both be visible. Share one request, stop when the
// last link scrolls away, and never transfer a poll across a change of signed-in owner.
const visible = new Map();
const links = new WeakMap();
let observer;

function stop(group) {
  clearTimeout(group.timer);
  group.request?.abort();
  visible.delete(group.id);
}

function show(group) {
  for (const link of group.links) {
    link.querySelector(".chat-run-state").textContent = group.text;
    link.dataset.state = group.state;
  }
}

async function refresh(group) {
  if (group.revision !== currentSessionRevision()) return stop(group);
  if (document.hidden || group.request || group.settled) return;
  const controller = new AbortController();
  group.request = controller;
  try {
    const { run } = await fetchRunDetail(group.id, { progress: true, signal: controller.signal });
    if (run?.id !== group.id) throw new Error();
    group.text = describe(run);
    group.state = run.state;
    group.settled = ["done", "stopped", "failed"].includes(run.state);
    group.failures = 0;
  } catch (error) {
    group.text = "Open run";
    group.state = "";
    group.settled = error.unauthorized || error.status === 403 || ++group.failures >= 3;
  }
  if (controller.signal.aborted) return;
  group.request = null;
  if (group.revision !== currentSessionRevision()) return stop(group);
  show(group);
  if (!group.settled && !document.hidden) {
    group.timer = setTimeout(() => refresh(group), group.failures ? 15000 : 5000);
  }
}

function track(entries) {
  for (const { target, isIntersecting } of entries) {
    const { id, revision } = links.get(target);
    let group = visible.get(id);
    if (!isIntersecting || !target.isConnected || revision !== currentSessionRevision()) {
      if (!target.isConnected) observer.unobserve(target);
      if (group?.links.delete(target) && !group.links.size) stop(group);
      continue;
    }
    if (group && group.revision !== revision) {
      stop(group);
      group = null;
    }
    if (!group) {
      group = { id, revision, links: new Set(), failures: 0 };
      visible.set(id, group);
      refresh(group);
    }
    group.links.add(target);
    if (group.text) show(group);
  }
}

export function runLink(run, { finished = false, id } = {}) {
  const key = runId(run);
  if (!key) return el("a", { class: "link chat-run-list", id, href: "#/runs", text: "View runs" });
  const title = run.repo ? "Workbench · " + run.repo : "Workbench run";
  const link = el("a", { class: "chat-run", id, href: runHref(run) },
    icon("runs"),
    el("span", { class: "chat-run-info" },
      el("span", { class: "chat-run-title", text: title }),
      el("span", { class: "chat-run-state", text: finished ? "Ended" : "Open run" }),
    ),
    icon("chevron"),
  );
  if (typeof IntersectionObserver !== "undefined") {
    if (!observer) {
      observer = new IntersectionObserver(track);
      document.addEventListener("visibilitychange", () => {
        for (const group of visible.values()) {
          clearTimeout(group.timer);
          if (!document.hidden) refresh(group);
        }
      });
    }
    links.set(link, { id: key, revision: currentSessionRevision() });
    observer.observe(link);
  }
  return link;
}
