// The server list is independent of the catalog. Existing servers never need an engine install.
import { el, formatSize } from "./dom.js";
import { icon, panel, skeleton } from "./components.js";
import { libraryDialog as dialog, libraryField as field } from "./model-library.js";
import {
  addModelRouterProvider, cancelLocalModelDownload, checkLocalServer, currentSessionRevision,
  deleteLocalModel, downloadLocalModel, fetchLocalEngineJob, fetchLocalEngineStatus,
  fetchLocalModelDownloads, fetchLocalModels, fetchLocalServers, fetchModelRouter,
  installLocalEngine, startLocalServer, stopLocalServer,
} from "./api.js";

function getContextWindow(entry) {
  if (!entry || !entry.settings) return null;
  const val = entry.settings.context ?? entry.settings.ctx;
  return typeof val === "number" && Number.isFinite(val) && val > 0 ? val : null;
}

function hardwareCapabilities(hwReport, recReport) {
  const hw = (hwReport && hwReport.hardware) || (recReport && recReport.hardware) || null;
  const os = String((hw && hw.os) || "").toLowerCase();
  const backend = String((hw && hw.backend) || "").toLowerCase();
  const gpuVendor = String((hw && hw.gpu_vendor) || "").toLowerCase();
  const gpus = Array.isArray(hw && hw.gpus) ? hw.gpus : [];
  const hasNvidia =
    gpuVendor === "nvidia" ||
    backend === "cuda" ||
    gpus.some((g) => String((g && g.vendor) || "").toLowerCase() === "nvidia");
  const isMac = os === "darwin" || os === "macos" || backend === "metal";
  return { hasInfo: Boolean(hw), isMac, hasNvidia, os };
}

function isBackendCompatible(backend, caps) {
  if (!caps.hasInfo) return true;
  const b = String(backend || "").toLowerCase();
  if (b === "metal") return caps.isMac;
  if (b === "cuda") return caps.hasNvidia;
  return true;
}

function resolveFitForModel(group, recReport) {
  if (recReport?.fits) return recReport.fits[group.id] || "";
  const rec = recReport && recReport.recommendation;
  if (!rec) return "";

  const candidates = [];
  if (rec.pick) candidates.push(rec.pick);
  if (Array.isArray(rec.alternatives)) candidates.push(...rec.alternatives);

  for (const item of candidates) {
    const matchById = item && item.id && group.ids.has(item.id);
    const matchByModel =
      item &&
      item.model &&
      group.model &&
      String(item.model).toLowerCase() === String(group.model).toLowerCase();
    if ((matchById || matchByModel) && item.sizing && item.sizing.fit) {
      return String(item.sizing.fit).toLowerCase();
    }
  }

  return "";
}

function modelsForComputer(raw, hardware, recommendation, backend, server, jobs) {
  const caps = hardwareCapabilities(hardware, recommendation);
  const rec = recommendation?.recommendation;
  const groups = new Map();
  for (const entry of raw || []) {
    const backends = (entry.backends || []).map((b) => b.toLowerCase());
    if (backends.length && !backends.some((b) => isBackendCompatible(b, caps))) continue;
    const size = entry.total_bytes || entry.download_bytes || 0;
    const name = entry.label || entry.model || entry.id;
    // Sharing a download doesn't imply sharing its engine arguments. Start
    // the exact selected variant, including during progress and after restart.
    const key = [entry.repo, entry.model || name, entry.engine, size].join("|");
    const running = server?.running && entry.id === server.model_id;
    const pick = rec?.pick?.id === entry.id;
    const priority = running ? 6 : inProgress(jobs[entry.id]) ? 5 : pick && backends.includes(backend) ? 4
      : backends.includes(backend) ? 3 : pick ? 2 : 1;
    const group = groups.get(key) || { ids: new Set(), backends: new Set(), priority: 0 };
    if (priority > group.priority || (priority === group.priority && entry.rank < group.rank)) {
      Object.assign(group, { id: entry.id, entry, priority, name, size, rank: entry.rank || 999,
        installed: entry.installed, model: entry.model, min_memory_gib: entry.min_memory_gib,
        context: getContextWindow(entry), running, pick });
    }
    group.ids.add(entry.id);
    for (const b of backends) group.backends.add(b);
    groups.set(key, group);
  }
  const list = [...groups.values()];
  for (const model of list) {
    model.fit = resolveFitForModel(model, recommendation);
    model.external = model.entry.engine && model.entry.engine.toLowerCase() !== "llama.cpp";
    model.activeJob = [...model.ids].map(id => jobs[id]).find(inProgress) || jobs[model.id];
  }
  return list.sort((a, b) => Number(!!b.running) - Number(!!a.running)
    || Number(!!b.installed) - Number(!!a.installed) || Number(!!b.pick) - Number(!!a.pick)
    || Number(!!a.external) - Number(!!b.external) || a.rank - b.rank || a.size - b.size);
}

const inProgress = job => ["queued", "checking", "downloading", "verifying"].includes(job?.phase);
const reviewed = ({ pid, started_at, model_id }) => ({ pid, started_at, model_id });
const label = (text, cls = "muted") => el("span", { class: cls, text });
const hint = text => el("p", { class: "hint", text });
const btn = (text, click, cls = "", disabled = false) =>
  el("button", { type: "button", class: "btn sm " + cls, text, disabled, on: { click } });
const actions = (...items) => el("div", { class: "local-actions" }, items);
const summary = (title, detail, pick = false) => el("div", { class: "library-name" + (pick ? " rec-card" : "") },
  el("strong", { text: title }), detail ? label(detail, "muted model-meta-row") : null);
const join = (...items) => items.filter(Boolean).join(" · ");
const contextLabel = n => !n ? "" : (n % 1024 ? n.toLocaleString() : n / 1024 + "K") + " context";
const fitLabel = fit => ({ comfortable: "Fits", tight: "Tight fit", no: "Needs more memory", try: "May run slowly" }[fit] || "");
const sameBase = (a, b) => {
  const normalize = s => String(s || "").replace("://localhost:", "://127.0.0.1:").replace(/\/(v1\/?)?$/, "");
  return normalize(a) === normalize(b);
};
const shortBase = base => base?.replace(/^https?:\/\//, "").replace(/\/v1\/?$/, "");
const loopback = base => /^https?:\/\/(localhost|127\.0\.0\.1|\[::1\])(:[0-9]+)?(\/|$)/i.test(base);
const backendName = b => ({ cpu: "CPU", cuda: "CUDA", metal: "Metal", vulkan: "Vulkan" }[b] || b);

let install = null;

// Chats, Work and routines each need a default model, so the first one becomes it. A later model
// never replaces what the person chose.
export function firstDefault(router) {
  return router && !router.active_default && !router.has_agent_defaults && router.defaults_revision
    ? { set_default: true, apply_to_all_agents: true, expected_defaults: router.defaults_revision }
    : { set_default: false, apply_to_all_agents: false };
}

export const defaultNow = isDefault => isDefault ? "It is your default model now." : "Your default model stays the same.";

export const localModelName = id =>
  id.split("/").pop().replace(/[^a-zA-Z0-9 ._-]/g, " ").trim().slice(0, 48) || "Local model";

export function localModels({ hardware, recommendation, models, loading, onChat, onLibraryChange, onAdd, onConnected }) {
  const revision = currentSessionRevision();
  let stopped = false, timer = 0, version = 0, serverVersion = 0;
  let engine = null, engineError = "", router = null, detected = null, jobs = {}, busy = "";
  let scanError = "", accountsError = "", jobError = "";
  let limit = 8;
  const live = () => !stopped && revision === currentSessionRevision();
  if (install?.revision !== revision) install = null;
  const library = panel("Local model library", { id: "local-library" });
  const servers = panel("Your servers", { id: "local-servers", actions: [
    btn("Rescan", () => refresh(true), "quiet"),
  ] });
  const runtime = panel("Local engine", { id: "local-runtime" });
  const search = el("input", { type: "search", placeholder: "Find a model", id: "local-search",
    attrs: { "aria-label": "Find a local model" } });
  const filter = el("select", { id: "local-filter", attrs: { "aria-label": "Show models" } },
    el("option", { value: "all", text: "All models" }), el("option", { value: "fit", text: "Fits this computer" }),
    el("option", { value: "installed", text: "On disk" }));
  const list = el("div", { class: "local-results" });
  const message = el("div", { class: "local-feedback", attrs: { role: "status" } });
  const folder = el("p", { class: "hint models-library-hint", attrs: { "data-level": "build" } });
  library.body.append(el("div", { class: "library-tools" },
    el("div", { class: "library-search" }, icon("search"), search), filter), list, folder);
  const node = el("div", { class: "models-columns local-layout" },
    library.el, el("div", { class: "local-side" }, message, servers.el, runtime.el));
  const connections = () => (router?.routes || []).filter(r => r.kind === "shared_provider" && loopback(r.host));
  const saved = (base, id, managed = false) => connections().find(r =>
    (!managed || r.provider_id === "eva_local") && sameBase(base, r.host) && r.raw_model === id);
  const show = (text, failed = false) => {
    if (!live()) return;
    message.textContent = text;
    message.classList.toggle("field-error", failed);
  };
  const chat = id => {
    if (!live()) return;
    const issue = onChat("harness", "", id);
    if (issue) show(issue, true);
  };
  async function connect(base, model, name, managed) {
    const existing = saved(base, model, managed);
    if (existing) return { id: existing.connection_id };
    const res = await addModelRouterProvider({
      label: name.trim(), model, provider: managed ? "eva_local" : "openai_compat",
      base_url: base, keyless: !managed, reasoning_effort: "auto",
      ...firstDefault(await fetchModelRouter().catch(() => null)),
    });
    onConnected?.();
    if (live()) {
      show(name + " added.");
      if (busy !== "start") reloadAccounts();
    }
    return { id: "shared:" + res.id, isDefault: res.set_default };
  }

  function add(initial = "") {
    const ui = dialog("Add local model");
    const address = el("input", { type: "text", id: "local-address", value: initial,
      placeholder: "Port or address", autocomplete: "off", maxLength: 256, spellcheck: false });
    const check = () => ui.run(async () => {
      ui.status.textContent = "Checking this server…";
      let result;
      try {
        result = await checkLocalServer(address.value.trim());
      } catch (error) {
        if (ui.live() && error?.message?.includes("needs a key")) {
          ui.actions.replaceChildren(btn("Add an account", () => { ui.close(); onAdd(); }), checkButton);
        }
        throw error;
      }
      if (!ui.live() || !live()) return;
      const { base, models: items, managed } = result;
      const choice = el("select", { id: "local-model" },
        items.map(item => el("option", { value: item.id, text: item.id })));
      const name = el("input", { type: "text", maxLength: 48, id: "local-name", autocomplete: "off" });
      const back = btn("Back", () => add(address.value), "quiet");
      const choose = () => {
        const id = choice.value;
        const existing = saved(base, id);
        const item = items.find(m => m.id === id);
        name.value = existing?.label || localModelName(id);
        name.disabled = !!existing;
        ui.status.textContent = existing ? "Already connected." : contextLabel(item?.context);
        const next = existing ? btn("Use in Chat", () => { ui.close(); chat(existing.connection_id); }, "primary")
          : btn("Add model", () => ui.run(async () => {
            if (!name.value.trim()) throw new Error("Give this model a name.");
            const connection = await connect(base, id, name.value, !!managed);
            if (!ui.live()) return;
            ui.status.textContent = "";
            ui.body.replaceChildren(summary(name.value, join(id, shortBase(base))), hint("Ready in Chat and Work. " + defaultNow(connection.isDefault)));
            ui.actions.replaceChildren(btn("Done", ui.close), btn("Use in Chat", () => { ui.close(); chat(connection.id); }, "primary"));
          }), "primary");
        ui.actions.replaceChildren(back, next);
      };
      choice.addEventListener("change", choose);
      ui.body.replaceChildren(hint(shortBase(base)), field("Model", choice), field("Display name", name));
      choose();
      queueMicrotask(() => { if (ui.live()) choice.focus(); });
    });
    const checkButton = btn("Check server", check, "primary");
    address.addEventListener("keydown", e => { if (e.key === "Enter") check(); });
    address.addEventListener("input", () => { ui.status.textContent = ""; ui.actions.replaceChildren(checkButton); });
    ui.body.append(field("Server on this computer", address), actions(...[
      ["Ollama", "11434"], ["LM Studio", "1234"], ["llama.cpp", "8080"],
    ].map(([label, port]) => btn(label, () => { address.value = port; check(); }))),
    hint("No server yet? Choose a download in the local model library."));
    ui.actions.append(checkButton);
    ui.show();
    address.focus();
    if (initial) check();
  }

  const catalog = () => modelsForComputer(models?.models, hardware, recommendation,
    engine?.info?.installed_backend || engine?.info?.backend || recommendation?.recommendation?.backend,
    engine?.server, jobs);

  function confirm(title, details, action, fn, danger = false) {
    const ui = dialog(title);
    ui.body.append(...details.filter(Boolean));
    const submit = btn(action, () => ui.run(async () => {
      await fn(ui);
      if (ui.live()) ui.close();
    }), danger ? "danger" : "primary");
    ui.actions.append(btn("Cancel", ui.close, "quiet"), submit);
    ui.show();
    return ui;
  }

  function download(model) {
    const { entry, name, size, context, external } = model;
    confirm("Download model", [
      summary(name, join(size && formatSize(size), contextLabel(context), entry.licence)),
      entry.repo && hint("From " + entry.repo),
      entry.licence_note && el("p", { text: entry.licence_note }),
      model.fit === "no" && hint("This model may exceed the available memory."),
      external && hint("Requires " + entry.engine + ". Start that server separately, then add its port here."),
      entry.tool_calling === "weak" && hint("Best for short chats. Tool use may be unreliable."),
    ], "Download", async () => {
      await downloadLocalModel(model.id);
      if (!live()) return;
      jobs[model.id] = { phase: "queued", id: model.id };
      show("");
      paintLibrary();
      schedulePoll();
    });
  }

  function setupEngine() {
    const info = engine?.info || {};
    const backend = el("select", { id: "local-backend" },
      el("option", { value: "", text: join("Automatic", backendName(info.backend)) }));
    const choices = info.system === "macos" || info.system === "darwin" ? ["metal", "cpu"] : ["cuda", "vulkan", "cpu"];
    for (const id of choices) backend.append(el("option", { value: id, text: backendName(id) }));
    const size = hint("");
    const describe = () => {
      size.textContent = (!backend.value || backend.value === info.backend) && info.download_bytes
        ? formatSize(info.download_bytes) + " download" : "";
    };
    backend.addEventListener("change", describe);
    describe();
    confirm("Install local engine", [field("Run llama.cpp with", backend), size], "Install", async () => {
      const result = await installLocalEngine(backend.value ? { backend: backend.value } : {});
      if (revision !== currentSessionRevision()) return;
      install = { revision, id: result.job_id, job: result.job };
      show("");
      if (live()) {
        paintEngine();
        schedulePoll();
      }
    });
  }

  function start(model, connection) {
    const existing = connection || connections().find(r => r.provider_id === "eva_local" && r.raw_model === model.id);
    const current = engine?.server?.running ? engine.server : null;
    const port = el("input", { type: "number", min: 1, max: 65535, required: true,
      value: existing ? new URL(existing.host).port || 80 : current?.port || 10532, id: "local-port" });
    const context = el("input", { type: "number", min: 1, required: true,
      value: model.context || 8192, id: "local-context" });
    const name = el("input", { type: "text", maxLength: 48, id: "local-name",
      value: existing?.label || model.name.slice(0, 48) });
    const installed = engine?.info?.installed_backend;
    const warning = installed && model.backends.size && !model.backends.has(installed);
    const note = hint("");
    confirm(current ? "Switch local model" : "Start local model", [
      summary(model.name, join("llama.cpp", backendName(installed))),
      current && hint("Switching stops " + current.model_id + " and ends its active requests."),
      warning && hint("This download is intended for " + [...model.backends].map(backendName).join(" or ") + "."),
      field("Display name", name), el("div", { class: "local-options" }, field("Port", port), field("Context length", context)), note,
    ], current ? "Switch model" : "Start", async (ui) => {
      if (!port.reportValidity() || !context.reportValidity() || !name.value.trim()) throw new Error("Check the name, port and context.");
      ui.status.textContent = "Starting model…";
      busy = "start";
      paint();
      try {
        await startLocalServer({ model_id: model.id, port: Number(port.value), context: Number(context.value),
          replace: current ? reviewed(current) : undefined });
        const verified = await fetchLocalEngineStatus();
        const server = verified?.server;
        if (live()) {
          if (!server?.running || server.model_id !== model.id || !loopback(server.address) ||
              Number(new URL(server.address).port || 80) !== port.valueAsNumber) {
            throw new Error("Could not verify the server on this port. Check Running models before connecting.");
          }
          // Publish the verified process before the account list can show
          // its new label. An earlier status read must not restore old controls.
          version++;
          engine = verified;
          engineError = "";
          const base = new URL("/v1", server.address).href;
          await connect(base, model.id, name.value, true);
          show(name.value + " is running.");
        }
      } finally {
        busy = "";
        if (live()) { paint(); refresh(); }
      }
    });
    const update = () => {
      const prior = connections().find(r => r.provider_id === "eva_local" && r.raw_model === model.id &&
        Number(new URL(r.host).port || 80) === port.valueAsNumber);
      name.disabled = !!prior;
      if (prior) name.value = prior.label;
      note.textContent = prior ? "Uses the saved connection." : "Adds a connection for Chat and Work.";
    };
    port.addEventListener("input", update);
    update();
    name.focus();
  }

  async function perform(id, fn) {
    if (busy || !live()) return;
    busy = id;
    show("");
    paint();
    try { await fn(); }
    catch (error) { show(error.message || "Try again.", true); }
    finally { busy = ""; if (live()) paint(); }
  }

  function stopServer(server) {
    confirm("Stop local server?", [
      hint("Active requests to " + server.model_id + " will end. The download stays on disk."),
    ], "Stop server", async () => {
      busy = "stop";
      paint();
      try {
        await stopLocalServer(reviewed(server));
        if (!live()) return;
        version++;
        const current = engine?.server;
        if (current && current.model_id === server.model_id && current.pid === server.pid && current.started_at === server.started_at) {
          engine = { ...engine, server: null };
        }
        show("Local server stopped.");
      } finally {
        busy = "";
        if (live()) { paint(); refresh(); }
      }
    });
  }

  function remove(model) {
    confirm("Remove download?", [
      summary(model.name, model.size ? formatSize(model.size) : ""),
      hint("Eva will remove the model files from this computer. You can download them again."),
    ], "Remove download", async () => {
      await deleteLocalModel(model.id);
      if (!live()) return;
      delete jobs[model.id];
      await reloadModels();
      show("Download removed.");
    }, true);
  }

  function paintLibrary() {
    const query = search.value.toLowerCase().trim();
    const filtered = catalog().filter(m =>
      (!query || [m.name, m.model, ...m.ids, m.entry.engine].join(" ").toLowerCase().includes(query))
      && (filter.value === "all" || (filter.value === "fit" ? ["comfortable", "tight", "listed"].includes(m.fit) : m.installed)));
    library.countNode.textContent = models ? String(filtered.length) : "";
    folder.textContent = models?.library || "";
    if (!models && loading) return list.replaceChildren(skeleton(4, "models"));
    const rows = [];
    const engineReady = !!(engine?.binary_found || engine?.info?.engine_ready);
    for (const model of filtered.slice(0, limit)) {
      const job = model.activeJob;
      const active = inProgress(job);
      const running = engine?.server?.running && model.ids.has(engine.server.model_id);
      const other = engine?.server?.running && !running;
      const retry = job?.phase === "failed";
      const file = model.entry;
      const meta = join(model.size && "Size: " + formatSize(model.size), contextLabel(running ? engine.server.context : model.context),
        model.external ? "Requires " + file.engine : running ? "" : fitLabel(model.fit));
      const info = summary(model.name, meta, model.pick);
      if (model.pick && !model.external && !model.installed) info.append(label("Suggested for this computer", "local-pick"));
      let buttons = [];
      if (active) {
        const value = job.total ? Math.min(100, Math.floor(100 * job.done / job.total)) : 0;
        const text = job.phase === "checking" ? "Checking files" : job.total
          ? join(value + "%", job.rate > 0 && formatSize(job.rate) + "/s") : "Preparing download…";
        info.append(el("progress", { max: 100, value: job.total ? value : null, attrs: { "aria-label": "Download " + model.name } }), label(text));
        buttons.push(btn("Cancel", () => perform(model.id, async () => {
          await cancelLocalModelDownload(job.id);
          schedulePoll();
        }), "quiet", !!busy));
      } else if (running) {
        buttons.push(label("Running", "local-pick"));
      } else if (model.installed) {
        if (model.external) buttons.push(btn("Connect server", () => add()));
        else if (!engineReady) info.append(label("On disk"));
        else buttons.push(btn(other ? "Switch" : "Start", () => start(model), other ? "" : "primary", !!busy || !!install));
        buttons.push(btn("Remove", () => remove(model), "quiet", !!busy));
      } else {
        if (retry) info.append(label(job.message || "Download failed.", "field-error"));
        if (job?.phase === "cancelled") info.append(label("Download cancelled."));
        const resume = job?.phase === "cancelled" || file.have_bytes > 0;
        buttons.push(btn(retry ? "Retry" : resume ? "Resume" : "Download", () => download(model), "", !!busy));
      }
      rows.push(el("div", { class: "local-row", attrs: { "data-local-id": model.id } }, info, actions(...buttons)));
    }
    if (!rows.length) rows.push(hint(filter.value === "installed" && !query ? "No models downloaded yet." : "No matching models."));
    if (filtered.length > limit) rows.push(btn("Show more", () => { limit += 8; paintLibrary(); }, "quiet"));
    list.replaceChildren(...rows);
  }

  function paintServers() {
    const items = [];
    const server = engine?.server;
    const savedRoutes = connections();
    const current = server?.running && saved(server.address, server.model_id, true);
    const listed = new Set();
    if (server?.running) {
      const name = current?.label || catalog().find(m => m.ids.has(server.model_id))?.name || server.model_id;
      const use = current ? btn("Use in Chat", () => chat(current.connection_id), "primary", !server.healthy || !!busy)
        : btn("Add model", () => add(server.address), "", !server.healthy || !!busy);
      items.push(el("div", { class: "local-row" },
        summary(name, join(server.healthy ? "Running" : "Starting", shortBase(server.address), contextLabel(server.context))),
        actions(use, btn("Stop", () => stopServer(server), "quiet", !!busy))));
    }
    for (const route of savedRoutes) {
      if (current && route.id === current.id) continue;
      const local = route.provider_id === "eva_local";
      const model = local && catalog().find(m => m.ids.has(route.raw_model));
      const ready = route.ready && !local;
      const launch = model?.installed && !server?.running && !!engine?.binary_found && !model.external;
      const state = local ? (model && !model.installed ? "Download needed" : "Stopped") : route.raw_model;
      items.push(el("div", { class: "local-row" }, summary(route.label, join(shortBase(route.host), state)),
        ready ? btn("Use in Chat", () => chat(route.connection_id)) :
          launch ? btn("Start", () => start({ ...model, id: route.raw_model }, route), "", !!busy || !!install) : null));
    }
    for (const ep of detected?.endpoints || []) {
      if (!ep.base || !loopback(ep.base) || listed.has(ep.base) || (server?.running && sameBase(server.address, ep.base))) continue;
      listed.add(ep.base);
      const ids = (ep.models || []).map(m => m.id || m).filter(id => !saved(ep.base, id));
      if (!ids.length && savedRoutes.some(r => sameBase(ep.base, r.host))) continue;
      const details = ids.length ? ids.length + (ids.length === 1 ? " model" : " models") : "";
      const title = ep.label?.replace(/\s*\((?:127\.0\.0\.1|localhost):\d+\)$/, "") || ep.kind || "Model server";
      items.push(el("div", { class: "local-row" }, summary(title, join(shortBase(ep.base), details)),
        btn("Connect", () => add(ep.base))));
    }
    if (accountsError) items.push(hint(accountsError));
    if (scanError) items.push(hint(scanError));
    if (!items.length && (!router || !detected || (!engine && !engineError))) items.push(skeleton(2, "servers"));
    if (!items.length) items.push(hint("Connect Ollama, LM Studio or another local server by port."), btn("Enter a port", () => add()));
    servers.body.replaceChildren(...items);
  }

  function paintEngine() {
    const info = engine?.info;
    const job = install?.job;
    const rows = [];
    if (job) {
      rows.push(summary("Installing llama.cpp", job.message || "Preparing…"),
        el("progress", { max: 100, value: job.percent || null, attrs: { "aria-label": "Engine installation" } }));
    } else if (engineError) {
      rows.push(hint(engineError), btn("Retry", () => refresh(true)));
    } else if (!info) {
      rows.push(skeleton(2, "engine"));
    } else {
      const ready = !!(info.engine_ready || engine.binary_found);
      const installed = backendName(info.installed_backend || info.backend);
      const detail = ready ? join(installed, "Installed")
        : "Install once to run downloads with " + (backendName(info.backend) || "llama.cpp") + ".";
      rows.push(el("div", { class: "local-row" }, summary("llama.cpp", detail),
        !engine.server?.running ? btn(ready ? "Change engine" : "Install", setupEngine, "", !!busy) : null));
    }
    if (jobError) rows.push(hint(jobError));
    runtime.body.replaceChildren(...rows);
  }

  function paint() {
    if (!live()) return;
    paintLibrary();
    paintServers();
    paintEngine();
  }

  async function reloadModels() {
    const data = await fetchLocalModels({ fresh: true });
    if (!live()) return;
    models = data;
    onLibraryChange?.(data);
    paint();
  }

  async function reloadAccounts() {
    const now = ++serverVersion;
    try {
      const routes = await fetchModelRouter();
      if (!live() || now !== serverVersion) return;
      router = routes;
      accountsError = "";
    } catch {
      if (!live() || now !== serverVersion) return;
      accountsError = "Could not load connections. Rescan to retry.";
    }
    paintServers();
  }

  async function reloadEngine(now) {
    try {
      const result = await fetchLocalEngineStatus();
      if (!live() || version !== now) return;
      engine = result;
      engineError = "";
    } catch {
      if (!live() || version !== now) return;
      engineError = "Could not check the local engine.";
    }
    paint();
  }

  function schedulePoll() {
    if (timer || !live()) return;
    timer = setTimeout(() => {
      timer = 0;
      if (live()) poll(version);
    }, 1000);
  }

  async function poll(now) {
    const recent = install;
    const [download, engineJob] = await Promise.allSettled([
      fetchLocalModelDownloads(), recent ? fetchLocalEngineJob(recent.id) : null,
    ]);
    if (!live() || now !== version) return;
    let more = false;
    jobError = "";
    if (download.status === "fulfilled") {
      const next = download.value?.jobs || {};
      const finished = Object.entries(next).some(([id, job]) => job.phase === "done" && jobs[id]?.phase !== "done");
      jobs = next;
      more = Object.values(jobs).some(inProgress);
      if (finished) reloadModels().catch(() => show("Download complete. Rescan to load it.", true));
    } else {
      jobError = "Could not check downloads. Rescan to retry.";
    }
    if (recent && recent === install) {
      const job = engineJob.value?.job;
      if (job?.status === "running") {
        install.job = job;
        more = true;
      } else {
        install = null;
        if (job?.status !== "done") show(job?.error || job?.message || "Could not check installation.", true);
        else show("Local engine installed.");
        reloadEngine(now);
      }
    }
    paintLibrary();
    paintEngine();
    if (more) schedulePoll();
  }

  function refresh(fresh = false) {
    const now = ++version;
    reloadEngine(now);
    reloadAccounts();
    poll(now);
    if (fresh) reloadModels().catch(() => show("Could not reload the library.", true));
    fetchLocalServers({ fresh }).then(result => {
      if (!live() || now !== version) return;
      detected = result;
      scanError = "";
      paintServers();
    }).catch(() => {
      if (!live() || now !== version) return;
      scanError = "Scan unavailable. You can still add a port.";
      paintServers();
    });
  }

  search.addEventListener("input", () => { limit = 8; paintLibrary(); });
  filter.addEventListener("change", () => { limit = 8; paintLibrary(); });
  paint();
  if (typeof fetch === "function" && !loading) refresh();
  return { node, add, refresh, stop() { stopped = true; clearTimeout(timer); } };
}
