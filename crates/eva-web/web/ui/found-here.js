// Sign-ins, API keys and model servers that are already on Eva's computer.
// Names only: a key's value never reaches the browser.
import { addModelRouterProvider, checkLocalServer, fetchModelRouter } from "./api.js";
import { el } from "./dom.js";
import { mark } from "./components.js";
import { firstDefault, localModelName } from "./local-models.js";

const address = base => String(base || "").replace("://localhost:", "://127.0.0.1:").replace(/\/(v1\/?)?$/, "");

/** Running servers that no saved account and no model in the settings file uses yet. */
export function newServers(endpoints, routes = []) {
  const saved = new Set(routes.filter(r => r.kind === "shared_provider" || (r.kind === "lane" && r.enabled))
    .map(r => address(r.server || r.host)));
  return (endpoints || []).filter(e => e?.base && e.models?.length && !saved.has(address(e.base)))
    .map(e => ({
      base: e.base,
      name: e.label?.replace(/\s*\((?:127\.0\.0\.1|localhost):\d+\)$/, "") || e.kind || "Model server",
      detail: (e.models.length === 1 ? localModelName(e.models[0].id) : e.models.length + " models") + " · " + address(e.base).replace(/^https?:\/\//, ""),
    }));
}

/** Save the only model of a running server. Without an answer, or with more than one model, the person has to choose. */
export async function addFoundServer(server) {
  const [found, router] = await Promise.all([checkLocalServer(server.base).catch(() => null), fetchModelRouter()]);
  if (found?.models?.length !== 1 || found.managed) return null;
  const [{ id: model }] = found.models;
  const taken = new Set((router.routes || []).map(r => r.label?.toLowerCase()));
  const name = localModelName(model);
  let label = name;
  for (let n = 2; taken.has(label.toLowerCase()); n++) label = name + " " + n;
  const added = await addModelRouterProvider({ label, model, provider: "openai_compat", base_url: found.base, keyless: true,
    reasoning_effort: "auto", ...firstDefault(router) });
  return { label, connection: "shared:" + added.id, isDefault: added.set_default };
}

function row(id, title, detail, action, use) {
  const button = el("button", { type: "button", class: "btn sm", text: action,
    attrs: { "aria-label": action + " · " + title }, on: { click: () => use(button) } });
  return el("div", { class: "row", attrs: { role: "group", "aria-label": title, "data-found": id } },
    mark("idle"),
    el("div", { class: "row-main" }, el("span", { class: "row-title", text: title }), el("span", { class: "row-meta", text: detail })),
    el("div", { class: "model-account-actions" }, button));
}

export function foundHere({ signIns, keys, servers, onKey, onServer }) {
  return el("section", { id: "models-found", class: "models-accounts models-group", attrs: { "aria-label": "Found on this computer" } },
    el("h2", { text: "Found on this computer" }),
    signIns,
    el("div", { class: "rows" },
      keys.map(key => row("key:" + key.name, key.provider_name + " API key",
        key.name + " · Only this name is saved", "Use this key", () => onKey(key))),
      servers.map(server => row("server:" + server.base, server.name, server.detail, "Use", button => onServer(server, button)))));
}
