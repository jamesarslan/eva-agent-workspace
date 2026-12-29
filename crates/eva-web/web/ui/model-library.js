// Browse OMP's actual selectors. Names are for display only, including for presets.
import { currentSessionRevision, fetchLocalPlugins, request, saveOmpWorkPreset } from "./api.js";
import { el } from "./dom.js";
import { icon } from "./components.js";
import { isNitro, NITRO_WARNING, rowName, searchMenu, takeRow } from "./model-store.js";
import { effortLabel } from "./chat-model-picker.js";
import { openDraft, setOpener, takeDraft } from "./drafts.js";

const packagePath = "/api/local/setup-package";
let dialog = null;

export function stopModelLibrary() {
  dialog?.close();
}

function button(label, click, style = "") {
  return el("button", { type: "button", class: "btn sm " + style, text: label, on: { click } });
}

function field(label, input) {
  return el("label", { class: "field" }, el("span", { text: label }), input);
}

export { modal as libraryDialog, field as libraryField };

function modal(title) {
  stopModelLibrary();
  const revision = currentSessionRevision();
  const body = el("div", { class: "dialog-body" });
  const status = el("p", { class: "library-feedback", attrs: { role: "status" } });
  const actions = el("div", { class: "actions" });
  const ui = { body, status, actions, draft: null, close: () => root.close(), show: () => root.showModal() };
  const close = button("Close", () => { ui.draft?.park(); root.close(); }, "quiet");
  const root = el("dialog", { class: "dialog library-dialog", attrs: { "aria-labelledby": "library-title" } },
    el("div", { class: "dialog-head" }, el("h2", { id: "library-title", class: "dialog-title", text: title }), close),
    body, status, actions);
  dialog = root;
  // A form with a draft keeps its changes when it is dismissed. See drafts.js.
  root.addEventListener("cancel", () => ui.draft?.park());
  root.addEventListener("close", () => {
    if (dialog === root) dialog = null;
    root.remove();
    ui.draft?.end();
  }, { once: true });
  const live = () => root.open && dialog === root && revision === currentSessionRevision();
  let busy = false;
  const run = async (fn) => {
    if (!live() || busy) return;
    busy = true;
    body.inert = actions.inert = true;
    status.textContent = "Working…";
    try {
      await fn();
    } catch (error) {
      if (live()) status.textContent = error?.status === 404 && title === "Transfer setup"
        ? "Setup transfer needs a newer Eva service." : error?.message || "Could not finish. Please try again.";
    } finally {
      busy = false;
      actions.inert = body.inert = false;
    }
  };
  document.body.append(root);
  return Object.assign(ui, { dialog: root, live, run });
}

function choice(values, initial, label) {
  const select = el("select", { attrs: { "aria-label": label } },
    values.map(([value, name]) => el("option", { value, text: name })));
  select.value = initial;
  return select;
}

function effort(levels, current) {
  // On your own server an empty choice means the level Eva asks for.
  const own = levels.includes("default");
  return choice([["", own && current ? "Default (" + effortLabel(current) + ")" : "Model default"], ...levels.map(level => [level, effortLabel(level)])],
    !own && levels.includes(current) ? current : "", "Thinking effort");
}

function changeRow(text, expand = false) {
  // Keep the full server review visible on demand, even for a many-role preset.
  const parts = text.split(" · ");
  if (parts[0] !== "OMP config.yml" || parts.length < 3) return el("li", { text });
  const [, name, roles, thinking] = parts;
  const assignments = roles.split(", ");
  return el("li", { class: "library-preset-change" },
    el("details", { open: expand || assignments.length === 1 },
      el("summary", {}, el("strong", { text: name }), el("span", { class: "muted",
        text: " · " + assignments.length + (assignments.length === 1 ? " role" : " roles") + (thinking ? " · " + thinking : "") })),
      el("div", { class: "library-role-list" }, assignments.map(line => el("div", { text: line })))));
}

// A package names services, never their installers or credentials. Only the
// local catalog can supply a setup action. Keep the review usable while it loads.
function showPluginSetup(ui, section, services, onSetup, canLeave) {
  if (!section || !onSetup || !Array.isArray(services) || !services.length) return;
  const rows = new Map([...section.querySelectorAll("li")].map(row => [row.textContent, row]));
  const missing = new Set(services.filter(id => rows.has("Plugin · " + id)));
  if (!missing.size) return;
  fetchLocalPlugins().then(report => {
    if (!ui.live() || !section.isConnected || !Array.isArray(report?.plugins)) return;
    const plugins = report.plugins.filter(p => missing.has(p.id) && !p.added && !p.accounts?.length);
    const ids = plugins.map(p => p.id);
    for (const plugin of plugins) {
      const row = rows.get("Plugin · " + plugin.id);
      const label = plugin.label || plugin.id;
      const setup = button("Set up", () => {
        if (!ui.live() || !canLeave()) return;
        ui.close();
        onSetup(ids, plugin.id);
      });
      setup.setAttribute("aria-label", "Set up " + label);
      setup.hidden = !canLeave();
      row.classList.add("library-plugin-change");
      row.replaceChildren(el("span", { text: label }), setup);
    }
  }).catch(() => { /* The original review still lists each missing service. */ });
}

function review(ui, data, onSaved, preset = false, onPluginSetup, onAdd) {
  const post = (apply, review) => request(packagePath, {
    method: "POST", redirect: "error", body: { package: data, apply, review },
  });
  return ui.run(async () => {
    const plan = await post(false);
    if (!ui.live()) return;
    const list = (title, items) => items?.length ? el("div", { class: "library-changes" },
      el("strong", { text: title + " (" + items.length + ")" }), el("ul", {}, items.map(item => changeRow(item, preset)))) : null;
    const reconnect = list("Missing or different on this computer", plan.reconnect);
    const fields = [...ui.body.childNodes];
    const controls = [...ui.actions.childNodes];
    const back = button(preset ? "Edit preset" : "Back", () => {
      ui.body.replaceChildren(...fields);
      ui.actions.replaceChildren(...controls);
      ui.status.textContent = "";
      (ui.body.querySelector("input:not([hidden])") || controls[0])?.focus();
    });
    ui.body.replaceChildren(...[
      list("Add", plan.add), reconnect, list("Keep unchanged", plan.keep),
    ].filter(Boolean));
    let canLeave = !plan.add.length;
    showPluginSetup(ui, reconnect, data.plugins, onPluginSetup, () => canLeave);
    ui.status.textContent = plan.add.length ? "" : reconnect ? "Nothing is added yet." : "No changes to apply.";
    ui.actions.replaceChildren(back);
    if (!plan.add.length) {
      if (onAdd && plan.reconnect?.some(text => text.startsWith("Account · "))) {
        ui.actions.append(button("Add an account", () => { ui.close(); onAdd(); }, "primary"));
      }
      return;
    }
    ui.actions.append(button(preset ? "Save preset" : "Apply changes", () => ui.run(async () => {
      const result = await post(true, plan.review);
      if (result.applied) ui.draft?.done();
      if (!ui.live()) return;
      if (!result.applied) throw new Error("Review this setup again before applying.");
      ui.actions.replaceChildren();
      ui.status.textContent = preset ? "Preset saved." : "Setup imported.";
      ui.body.replaceChildren(...[list("Added", result.add), reconnect].filter(Boolean));
      canLeave = true;
      for (const action of reconnect?.querySelectorAll(".library-plugin-change button") || []) action.hidden = false;
      onSaved(true);
      if (preset) ui.close();
    }), "primary"));
  });
}

export function transferSetup(onSaved, onPluginSetup, onAdd) {
  const ui = modal("Transfer setup");
  const input = el("input", { type: "file", accept: "application/json,.json", hidden: true });
  input.addEventListener("change", async () => {
    const file = input.files[0];
    if (!file) return;
    input.value = "";
    try {
      if (file.size > 2 * 1024 * 1024) throw new Error();
      const data = JSON.parse(await file.text());
      if (data?.format !== "eva-setup-v1") throw new Error();
      if (ui.live()) await review(ui, data, onSaved, false, onPluginSetup, onAdd);
    } catch {
      ui.status.textContent = "Choose an Eva setup JSON file up to 2 MB.";
    }
  });
  ui.body.append(el("p", { text: "Take your models and agent choices to Eva on another computer." }),
    el("p", { class: "hint", text: "The file has names only: models, accounts, presets, plugins, skills and tools. It has no keys, sign-ins, server addresses, cloud projects, permissions or chats." }),
    el("p", { class: "hint", text: "There, add the accounts first, with the same names. Import then shows what fits and what is missing before it changes anything." }), input);
  ui.actions.append(
    button("Import file", () => input.click()),
    button("Export setup", () => ui.run(async () => {
      const data = await request(packagePath, { redirect: "error" });
      if (!ui.live()) return;
      const file = new Blob([JSON.stringify(data, null, 2) + "\n"], { type: "application/json" });
      if (file.size > 2 * 1024 * 1024) throw new Error("This setup exceeds the 2 MB import limit.");
      const url = URL.createObjectURL(file);
      const download = el("a", { href: url, download: "eva-setup.json" });
      ui.body.append(download);
      download.click();
      download.remove();
      setTimeout(() => URL.revokeObjectURL(url), 30000);
      ui.status.textContent = data.skipped
        ? "Exported eva-setup.json. Skipped " + data.skipped + " unsupported or private entries."
        : "Exported eva-setup.json.";
    }), "primary"));
  ui.show();
}

// Built-in OMP roles that the setup service can save. Omitted roles inherit
// OMP's choices. Never copy account details or another program's selectors.
const presetRoles = new Map([
  ["plan", "Planning"], ["task", "Subtasks"], ["smol", "Fast tasks"], ["slow", "Thinking"],
  ["advisor", "Advisor"], ["vision", "Vision"], ["commit", "Commit messages"], ["memory", "Memory"],
  ["tiny", "Tiny tasks"], ["widget", "Job widgets"], ["image", "Images"], ["web", "Web search"], ["judge", "Judge"],
]);

function createPreset(onSaved, items, selector = "", level = "", draft = null) {
  const key = draft?.key || selector || "new";
  const kept = (draft || takeDraft("preset", key))?.data;
  const ui = modal("New OMP preset");
  const name = el("input", { type: "text", maxLength: 96, placeholder: "Daily coding", required: true, value: kept?.name || "" });
  const choices = el("datalist", { id: "preset-models" }, items.filter(item => item.kind === "omp_model")
    .map(item => el("option", { value: item.selector })));
  const modelField = value => el("input", { type: "text", value, placeholder: "openrouter/provider/model",
    required: true, attrs: { list: choices.id, pattern: ".*\\S.*", spellcheck: "false" } });
  const model = modelField(kept?.model ?? selector);
  const thinking = effort(["off", "minimal", "low", "medium", "high", "xhigh", "max", "auto"], kept?.thinking ?? level);
  const roles = new Map();
  const fields = el("div", { class: "library-roles" });
  const add = el("select", { attrs: { "aria-label": "Add a model role" } },
    el("option", { value: "", text: "Add a role…" }),
    [...presetRoles].map(([value, label]) => el("option", { value, text: label + " (" + value + ")" })));
  function showRole(role, value) {
    if (!presetRoles.has(role) || roles.has(role)) return;
    const option = [...add.options].find(o => o.value === role);
    const input = modelField(value);
    roles.set(role, input);
    option.disabled = true;
    add.disabled = roles.size === presetRoles.size;
    add.value = "";
    const remove = button("Remove", () => {
      roles.delete(role);
      row.remove();
      add.disabled = option.disabled = false;
      add.focus();
      add.dispatchEvent(new Event("input", { bubbles: true }));
    }, "quiet");
    remove.setAttribute("aria-label", "Remove " + option.text);
    const row = el("div", { class: "library-role" }, field(option.text, input), remove);
    if (role === "plan") {
      input.setAttribute("aria-describedby", "preset-plan-hint");
      row.append(el("span", { id: "preset-plan-hint", class: "hint",
        text: "OMP can use this model in its terminal. In Eva Work, plan mode may keep the main model." }));
    }
    fields.append(row);
    return input;
  }
  for (const [role, value] of Object.entries(kept?.roles || {})) showRole(role, value);
  add.addEventListener("change", () => showRole(add.value, "")?.focus());
  const assignments = () => Object.fromEntries([...roles].map(([key, input]) => [key, input.value.trim()]));
  ui.body.append(field("Preset name", name), field("Default model", model), field("Default thinking effort", thinking),
    el("p", { class: "hint", text: "Uses OMP’s sign-in. Leave a role out to keep OMP’s choice, or add a model with its own effort, such as vendor/model:high." }),
    fields, add, choices);
  ui.actions.append(button("Review preset", () => {
    if (!name.reportValidity() || !model.reportValidity()) return;
    for (const input of roles.values()) if (!input.reportValidity()) return;
    const entry = { name: name.value.trim(), model_roles: { default: model.value.trim(), ...assignments() } };
    if (thinking.value) entry.thinking_level = thinking.value;
    review(ui, { format: "eva-setup-v1", omp_presets: [entry] }, onSaved, true);
  }, "primary"));
  ui.show();
  ui.draft = openDraft("preset", { key, label: "New OMP preset", root: ui.dialog, restored: Boolean(kept),
    snapshot: () => ({ name: name.value, model: model.value, thinking: thinking.value, roles: assignments() }) });
  name.focus();
}

function modelName(item) {
  return item.kind === "omp_preset" ? item.selector : item.model_label || item.selector || item.engine;
}

function sourceKey(item) {
  switch (item.kind) {
    case "omp_preset": return "preset";
    case "detected_cli": return "cli";
    case "vendor_profile": return "profile";
    case "shared_provider":
    case "api_connection": return "account";
    case "lane": return "native";
    default: return "provider:" + item.provider;
  }
}

function subtitle(item) {
  if (item.provider === "openrouter" && [item.raw, item.model, item.selector, item.model_label].some(id => id?.endsWith(":nitro"))) {
    return (item.group_label || "OpenRouter") + " · " + NITRO_WARNING;
  }
  const agent = { harness: "Eva Native", omp: "OMP", claude: "Claude Code", codex: "Codex", pi: "Pi", freehand: "FreeHand" };
  switch (sourceKey(item)) {
    case "preset": return item.ready === false && item.detail
      ? [item.detail, item.model].filter(Boolean).join(" · ") : item.model || "OMP preset";
    case "cli": return "Installed agent";
    case "profile": return (agent[item.engine] || item.engine) + " · Linked sign-in";
    case "account": return item.group_label || item.provider_label || "Saved account";
    case "native": return "Eva Native";
    default: return [item.provider_label || item.provider, "OMP"].filter(Boolean).join(" · ");
  }
}

function choose(item, { onChat, onRefresh, current, items }) {
  const ui = modal(modelName(item));
  const live = item.kind === "omp_model";
  const cli = item.kind === "detected_cli";
  const native = item.kind === "lane";
  const omp = live || item.kind === "omp_preset";
  const account = sourceKey(item) === "account";
  const levels = live || native || item.offer ? item.thinking_levels || [] : [];
  const thinking = effort(levels, item.default_thinking);
  const selector = () => item.selector + (thinking.value ? ":" + thinking.value : "");
  ui.body.append(el("p", { class: "library-model-id", text: cli
    ? item.detail || "Uses the existing sign-in on this computer."
    : [subtitle(item), live ? item.selector : native ? item.model : item.offer ? item.raw : null].filter(Boolean).join(" · ") }));
  const engine = account ? choice([["harness", "Eva Native"], ["omp", "OMP"], ["pi", "Pi"]]
    .filter(([id]) => !item.agents || item.agents.includes(id)), "harness", "Chat agent") : null;
  if (engine) {
    if (!engine.value) engine.selectedIndex = 0;
    ui.body.append(field("Chat agent", engine));
  }
  if (levels.length) ui.body.append(field("Thinking effort", thinking));
  if (live) ui.body.append(button("Save as preset", () => createPreset(onRefresh, items, item.selector, thinking.value)));
  if (omp && item.can_use_in_work && typeof current === "string") {
    const work = button("Set for new OMP projects", () => ui.run(async () => {
      await saveOmpWorkPreset(current, selector());
      if (!ui.live()) return;
      ui.close();
      onRefresh(true, "Saved " + modelName(item) + " for new OMP projects.");
    }));
    const sync = () => { work.disabled = selector() === current; };
    thinking.addEventListener("change", sync);
    sync();
    ui.body.append(el("p", { class: "hint", text: "Work defaults apply to new OMP projects. Saved projects keep their choices." }));
    ui.actions.append(work);
  }
  if (item.can_use_in_chat && onChat) {
    ui.actions.append(button("Use in Chat", () => ui.run(async () => {
      const agent = engine?.value || item.engine;
      const chat = item.offer ? (await takeRow(item.offer.account, item.offer.row, thinking.value, agent)).chat
        : { engine: agent, model: omp || native ? selector() : "", profile: item.connection_id || "" };
      if (!ui.live()) return;
      const issue = onChat(chat.engine, chat.model, chat.profile);
      if (issue) ui.status.textContent = issue;
      else ui.close();
    }), "primary"));
  }
  ui.show();
}

export function modelLibrary({ catalog, connections, filters, onChat, onRefresh, current, onAdd }) {
  const items = (catalog || []).filter(r => {
    if (!r?.engine) return false;
    if (r.kind === "lane") return r.selector?.startsWith("lane:") && !r.connection_id;
    if (r.kind === "vendor_profile") return r.connection_id?.startsWith("vp_");
    if (["api_connection", "shared_provider"].includes(r.kind)) return /^(shared:|mc_)/.test(r.connection_id);
    return r.kind === "detected_cli" || (r.selector && ["omp_model", "omp_preset"].includes(r.kind));
  }).map(item => {
    if (sourceKey(item) !== "account") return item;
    const account = connections?.find(row => row.id === item.connection_id);
    return { ...item, agents: account?.chat_agents, raw: account?.model, ready: item.ready && account?.ready !== false };
  });
  const providers = new Map(items.filter(r => r.kind === "omp_model").map(r => [r.provider, r.provider_label || r.provider]));
  const sources = [["preset", "Saved presets"], ["account", "API accounts"], ["native", "Eva Native"],
    ["profile", "Linked sign-ins"], ["cli", "Installed agents"]].filter(([key]) => items.some(item => sourceKey(item) === key));
  const source = choice([["", "All sources"], ...sources,
    ...[...providers].sort((a,b) => a[1].localeCompare(b[1])).map(([k,v]) => ["provider:" + k, v + " · OMP"])],
    filters.source, "Filter by source");
  source.id = "models-source";
  const index = items.map(item => {
    const key = sourceKey(item);
    const detail = subtitle(item);
    const rank = item.is_chat_default || item.is_work_default ? 0 : key === "account" ? 1 :
      key === "preset" ? 2 : key.startsWith("provider:") ? 4 : 3;
    const text = [item.selector, item.model_label, item.model, item.raw, detail, item.provider, item.provider_label, item.engine, key]
      .join(" ").toLowerCase();
    return { item, key, detail, rank, text };
  }).sort((a,b) => a.rank - b.rank || Number(!a.item.ready) - Number(!b.item.ready));
  // A source can be missing while accounts still load. Remember the filter until the person changes it.
  if (source.selectedIndex < 0) source.value = "";
  const search = el("input", { id: "models-search", type: "search", placeholder: "Search models",
    value: filters.query, attrs: { "aria-label": "Search models, presets and providers" } });
  const count = el("span", { class: "library-count", attrs: { role: "status" } });
  const results = el("div", { class: "library-results" });
  const root = el("section", { class: "model-library", id: "models-detected-subscriptions", attrs: { "aria-label": "Model library" } },
    el("div", { class: "library-heading" }, el("h2", { text: "Model library" }), count,
      button("New preset", () => createPreset(onRefresh, items))),
    el("div", { class: "library-tools" }, el("div", { class: "library-search" }, icon("search"), search), source),
    results);
  // The catalog contains saved routes. Ask the same menu as Chat for unsaved Nitro routes.
  let stopSearch, offers = [];
  function findOffers() {
    stopSearch?.();
    offers = [];
    if (!/nitro/i.test(filters.query) || (source.value && source.value !== "account")) return;
    stopSearch = searchMenu(filters.query, accounts => {
      if (!root.isConnected) return;
      for (const account of accounts) {
        for (const row of account.models) {
          if (!isNitro(account, row) || row.route || row.custom) continue;
          const item = { kind: "shared_provider", engine: account.engine, agents: row.engines, provider: "openrouter",
            group_label: account.name, selector: row.id, raw: row.id, model_label: rowName(row), connection_id: account.id,
            ready: account.state === "ready", can_use_in_chat: true, thinking_levels: row.efforts,
            default_thinking: row.default_effort, offer: { account, row } };
          offers.push({ item, detail: subtitle(item) });
        }
      }
      paint();
    });
  }
  function paint() {
    const terms = filters.query.trim().toLowerCase().split(/\s+/);
    const matches = index.filter(({key, text}) =>
      (!source.value || source.value === key) && terms.every(t => text.includes(t)));
    matches.push(...offers);
    count.textContent = String(matches.length);
    results.replaceChildren();
    if (!matches.length) {
      const filtered = source.value || filters.query;
      results.append(el("div", { class: "library-empty" },
        el("p", { text: filtered ? "No matching models." : "No models found on this computer." }),
        filtered ? button("Clear filters", () => {
          search.value = source.value = "";
          reset();
          search.focus();
        }) : button("Add an account", onAdd)));
      return;
    }
    const limit = filters.limit;
    for (const { item, detail } of matches.slice(0, limit)) {
      const cli = item.kind === "detected_cli";
      const preset = item.kind === "omp_preset";
      const work = item.can_use_in_work && (preset || item.kind === "omp_model") && typeof current === "string";
      const unavailable = !item.ready || !(item.can_use_in_chat || work) || item.agents?.length === 0;
      const active = item.is_chat_default && item.is_work_default ? "Chat & Work" :
        item.is_chat_default ? "Chat" : item.is_work_default ? "Work" : "";
      const row = el("button", { type: "button", class: "library-item", disabled: unavailable,
        title: unavailable && preset ? detail : item.raw || (item.connection_id ? item.model_label : item.selector),
        attrs: { "data-kind": item.kind, "data-choice": [item.kind, item.engine, item.connection_id, item.selector].join("|") },
        on: { click: () => choose(item, { onChat, onRefresh, current, items }) } },
        icon(cli ? "computer" : preset ? "pin" : "models"),
        el("span", { class: "library-name" }, el("strong", { text: modelName(item) }), el("span", { text: detail })),
        unavailable || active ? el("small", { text: unavailable ? "Unavailable" : active }) : null,
        icon("chevron"));
      results.append(row);
    }
    if (matches.length > limit) results.append(button("Show more", () => {
      filters.limit += 25;
      paint();
      results.children[limit]?.focus();
    }, "quiet"));
  }
  function reset() {
    filters.query = search.value;
    filters.source = source.value;
    filters.limit = 8;
    findOffers();
    paint();
  }
  search.addEventListener("input", reset);
  search.addEventListener("keydown", event => {
    if (["ArrowDown", "Enter"].includes(event.key)) {
      event.preventDefault();
      results.querySelector(".library-item:enabled")?.focus();
    }
  });
  source.addEventListener("change", reset);
  findOffers();
  paint();
  setOpener("preset", (draft) => createPreset(onRefresh, items, "", "", draft), { owner: root });
  return root;
}
