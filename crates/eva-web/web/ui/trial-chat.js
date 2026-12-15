// Local practice belongs to a blank trial composer. It never uses the send
// path, a provider, a saved message or an agent's conversation history.
import { currentSessionRevision, fetchFolders, fetchLocalLook, fetchProjects, runOfflineChecks, trialFileId } from "./api.js";
import { icon, offlineChecks } from "./components.js";
import { announce, el } from "./dom.js";
import { detectSecrets } from "./secrets.js";

const LANGUAGES = new Set(("Rust TypeScript JavaScript Python Go C# F# Java Kotlin Swift C C++ Objective-C " +
  "Shell PowerShell Ruby PHP SQL HTML CSS Zig Lua Dart Scala Elixir Haskell R").split(" "));
// A CI file can contain arbitrary shell text. Show only familiar, literal
// suggestions. Never copy a script, absolute path, remote, or file name.
const CHECKS = new Set(["npm test", "pnpm test", "yarn test", "bun test", "cargo test",
  "pytest", "python -m pytest", "python3 -m pytest", "go test ./...", "dotnet test", "mix test"]);

function summary(report, folder) {
  const { limits, languages, size, proposed_check: check } = report || {};
  const n = limits?.files_seen;
  if (report?.schema_version !== 1 || report.folder !== folder || typeof limits?.hit !== "boolean" ||
      !Number.isSafeInteger(n) || n < 0 || !Number.isSafeInteger(limits.max_files) || n > limits.max_files ||
      !Array.isArray(limits.not_looked_at) || !Array.isArray(languages) || !Array.isArray(size?.largest_files) ||
      !Array.isArray(check?.commands)) throw new Error();
  const formats = [];
  for (const [suffix, label] of [[".glb", "GLB"], [".blend", "Blender"], [".gltf", "glTF"]]) {
    if (size.largest_files.some(f => typeof f?.path === "string" && f.path.toLowerCase().endsWith(suffix))) formats.push(label);
  }
  const candidate = check.commands.length === 1 ? check.commands[0] : "";
  return {
    files: n, partial: limits.hit || limits.not_looked_at.length > 0,
    languages: languages.map(l => l?.name).filter(name => LANGUAGES.has(name)).slice(0, 4),
    formats, check: CHECKS.has(candidate) ? candidate : "",
  };
}

function localProject(projects, id) {
  const rows = Array.isArray(projects) ? projects.filter(p => p?.id === id) : [];
  if (rows.length !== 1) return null;
  const p = rows[0], path = p.folder;
  if (p.shown !== true || p.folder_exists !== true || p.remote || (p.machine && p.machine !== "local") ||
      typeof p.name !== "string" || !p.name.trim() || /[\\/\x00-\x1f]/.test(p.name) || detectSecrets(p.name).length ||
      typeof path !== "string" || path !== path.trim() || !/^(?:\/[^/]|[a-z]:[\\/])/i.test(path) ||
      /[\x00-\x1f]|(?:^|[\\/])\.{1,2}(?:[\\/]|$)/.test(path) || detectSecrets(path).length) return null;
  return p;
}

function resultPanel(result) {
  return el("div", { class: "trial-chat-result" },
    el("strong", { text: (result.partial ? "Partial scan · " : "") + result.files +
      (result.files === 1 ? " file inspected" : " files inspected") }),
    result.languages.length ? el("span", { text: result.languages.join(" · ") }) : null,
    result.formats.length ? el("span", { text: "3D formats · " + result.formats.join(", ") }) : null,
    result.check ? el("span", {}, "Suggested check ", el("code", { text: result.check }), " (not run)") : null);
}

export function createTrialChat(read) {
  let active;
  function clear() { active = null; }
  function context() {
    const target = read();
    const trial = trialFileId(target?.health);
    if (!trial) return null;
    const features = target.health.features;
    const id = target.projectId;
    const project = id ? localProject(target.projects, id) : null;
    if (!Array.isArray(features) || (id
      ? !project || !features.includes("look") || !features.includes("projects")
      : !features.includes("offline_checks"))) return null;
    const key = JSON.stringify([currentSessionRevision(), trial, target.composer, id, project?.folder, project?.name]);
    return { key, id, folder: project?.folder, name: project?.name };
  }

  function current(job) {
    return job === active && job.node.isConnected && job.key === context()?.key;
  }

  async function inspect(job) {
    // Both the project and the trial's home-scoped folder picker must agree
    // on the exact directory. A matching display name is never sufficient.
    const sameProject = async () => {
      const p = localProject((await fetchProjects())?.projects, job.id);
      if (!p || p.folder !== job.folder || p.name !== job.name) throw new Error();
    };
    await sameProject();
    if (!current(job)) return;
    const listing = await fetchFolders(job.folder);
    if (listing?.path !== job.folder || !listing.parent) throw new Error();
    if (!current(job)) return;
    const result = summary(await fetchLocalLook(job.folder), job.folder);
    if (!current(job)) return;
    await sameProject();
    return result;
  }

  async function run(job, node) {
    if (job.running || job.node !== node || !current(job)) return;
    const hadFocus = node.contains(document.activeElement);
    job.running = true;
    job.error = "";
    paint(job);
    try {
      if (job.id) job.result = await inspect(job);
      else job.report = await runOfflineChecks();
    } catch (e) {
      job.error = job.id
        ? "Could not verify this project. Check the selected trial folder and try again."
        : e?.status === 409 ? "Another check is running. Try again shortly."
          : "Could not finish the checks. Check temporary storage and try again.";
    } finally {
      job.running = false;
      if (current(job)) {
        paint(job);
        if (hadFocus && document.activeElement === document.body) {
          job.node.querySelector("button")?.focus({ preventScroll: true });
        }
        const status = job.node.querySelector('[role="status"]');
        if (status?.innerText) announce(status.innerText);
      }
    }
  }

  function paint(job) {
    const node = job.node;
    const onRun = () => run(job, node);
    node.replaceChildren(
      el("div", { class: "trial-chat-label" }, icon(job.id ? "folder" : "computer"), "Offline trial"),
      job.id ? el("div", { class: "trial-chat-project" },
        el("h2", { text: job.name || "Selected project" }),
        el("p", { text: "Find file types and test options without edits or model calls." }),
        el("button", { class: "btn primary", type: "button", id: "trial-inspect",
          disabled: job.running, text: job.running ? "Inspecting…" : job.result || job.error ? "Inspect again" : "Inspect project",
          on: { click: onRun } }),
        el("div", { attrs: { role: "status" } }, job.running ? null : job.error
          ? el("p", { class: "field-error", text: job.error }) : job.result ? resultPanel(job.result) : null))
        : offlineChecks({ running: job.running, error: job.error, report: job.report, onRun }),
      el("div", { class: "trial-chat-next" },
        el("span", { text: "For replies in Chat" }),
        el("a", { class: "link", href: "#/models" }, "Connect a model", icon("forward"))));
  }

  function panel() {
    const target = context();
    if (!target) { clear(); return null; }
    if (active?.key !== target.key) active = target;
    active.node = el("section", { class: "trial-chat", id: "trial-chat", attrs: { "aria-label": "Offline trial" } });
    paint(active);
    return active.node;
  }
  return { panel, clear };
}
