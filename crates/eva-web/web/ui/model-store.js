// The menu of models as the server keeps it, shared by every place that shows one, and the rules
// that turn a row of it into the fields of a chat or a Work session.
import { changeModelMenu, currentSessionRevision, readModelMenu } from "./api.js";
import { modelName } from "./chat-model-picker.js";

const store = { view: null, problem: "", asking: null, refreshing: false, triedStale: 0, revision: 0 };
const watchers = new Set();
const RETRY_STALE = 10 * 60 * 1000;

export const menuView = () => store.view;
// An unnamed chat gets Eva's saved OMP choice. OMP's own startup model can be different.
export function ompChatDefault(report) {
  const saved = menuView()?.current?.chat;
  if (saved?.route?.engine === "omp" && !saved.route.profile && saved.route.model) {
    return { model: saved.route.model, level: saved.effort || "" };
  }
  const active = report?.active_summary?.chat;
  return active?.engine === "omp" && !active.account_id && active.model
    ? { model: active.model, level: active.thinking_level || "" } : null;
}

export const menuProblem = () => store.problem;
export const menuRefreshing = () => store.refreshing;

// Call `fn` when the menu changes. Returns a function that stops it.
export function watchMenu(fn) {
  watchers.add(fn);
  return () => watchers.delete(fn);
}

function changed() {
  for (const fn of [...watchers]) fn();
}

// Read the menu. Several callers at once share one request. It never asks a provider.
export function loadMenu({ force = false } = {}) {
  const revision = currentSessionRevision();
  if (store.revision !== revision) Object.assign(store, { view: null, asking: null, refreshing:false, problem:"", triedStale:0, revision });
  if (store.view && !force) return Promise.resolve(store.view);
  if (store.asking && !force) return store.asking;
  const asking = readModelMenu()
    .then(view => {
      if (store.asking === asking && Array.isArray(view?.accounts)) Object.assign(store, { view, problem: "" });
    }, error => {
      if (store.asking === asking) store.problem = error?.message || "The models could not be loaded.";
    })
    .then(() => {
      if (store.asking === asking) {
        store.asking = null;
        changed();
      }
      return store.view;
    });
  store.asking = asking;
  return asking;
}

export const NITRO_WARNING = "Nitro gives faster providers priority and may cost more.";
export const isNitro = (account, row) => row.nitro || (account.can_nitro && row.id.endsWith(":nitro"));

// A new search or a closed picker retires the previous answer, even for the same query.
export function searchMenu(search, show, account) {
  const revision = currentSessionRevision();
  let stopped = false;
  const timer = setTimeout(async () => {
    if (revision !== currentSessionRevision()) return;
    const found = await readModelMenu({ search, account }).catch(() => null);
    if (!stopped && revision === currentSessionRevision() && Array.isArray(found?.accounts)) show(found.accounts);
  }, 180);
  return () => { stopped = true; clearTimeout(timer); };
}

// Change the menu on the server, then show what it says now.
export async function changeMenu(action) {
  const answer = await changeModelMenu(action);
  await loadMenu({ force: true });
  return answer;
}

// Ask the providers for their lists: one account, all of them, or only lists older than a day.
export async function refreshMenu({ account, stale = false } = {}) {
  if (store.refreshing) return stale ? "" : "Another refresh is in progress. Try again when it finishes.";
  if (stale && Date.now() - store.triedStale < RETRY_STALE) return "";
  if (stale) store.triedStale = Date.now();
  const revision = currentSessionRevision(), before = store.view;
  store.refreshing = true;
  changed();
  try {
    const view = await changeModelMenu({ action: "refresh", stale, ...(account ? { account } : {}) });
    if (revision !== currentSessionRevision()) return "";
    // A provider refresh can finish after a default was changed. Read the
    // current choices rather than replacing them with its older snapshot.
    if (store.view !== before || store.asking) await loadMenu({ force: true });
    else if (Array.isArray(view?.accounts)) Object.assign(store, { view, problem: "" });
    return "";
  } catch (error) {
    return error?.message || "Refreshing the models failed. Try again.";
  } finally {
    if (revision === currentSessionRevision()) {
      store.refreshing = false;
      changed();
    }
  }
}

/** Whether other models answer a chat with this account when it cannot: it is what new chats start with, and the owner lets others take over. */
export function othersAnswer(profile, selector = "") {
  const next = store.view?.next;
  const model = levelOf(selector, "") === null && selector !== "default" ? "/" + selector.split(":")[0] : "";
  return Boolean(next?.can && next.on && next.first === profile + model && next.models.some(m => m.on && m.ready));
}

export const rowName = (row) => row.name || modelName(row.model || row.id);

/** The name of a model that takes over. */
export const nextName = (model) => rowName({ name: model.name, model: model.model || model.label, id: model.id });

const LEVELS = new Set(["off", "minimal", "low", "medium", "high", "xhigh", "max", "default"]);

// The same rule as `with_level` on the server.
export const withLevel = (model, level) => (!level ? model : model ? model + ":" + level : "thinking:" + level);

// The level behind `model` in a selector, or null when the selector names something else.
function levelOf(selector, model) {
  if (selector === model) return "";
  const front = (model || "thinking") + ":";
  const level = selector.startsWith(front) ? selector.slice(front.length) : "";
  return LEVELS.has(level) ? level : null;
}

// A saved API account names its model itself, and other programs take no level for one message.
const byAccount = (route) => Boolean(route.profile) && !route.model;

// Eva Native uses some sign-ins of a vendor's program itself. The program then still has a route of
// its own, for a chat or a session that a person fixed to it.
export const routeIn = (row, program) => (program && row.own?.engine === program ? row.own : row.route);

// The fields for Chat and Work. The same rule as `Pick` on the server. `program` is another program
// for this chat than the one Eva takes by itself.
export function finishPick(account, row, effort, program = "") {
  const { engine, profile, model, work } = routeIn(row, program);
  const omp = work.harness === "omp";
  const other = program && program !== engine;
  return {
    account: account.id, model: row.id, effort, name: rowName(row),
    chat: other ? { engine: program, profile, model: byAccount(row.route) ? "" : withLevel(model, effort) }
      : { engine, profile, model: withLevel(model, effort) },
    work: {
      harness: work.harness, model_connection: work.model_connection,
      preset: omp ? withLevel(work.preset, effort) : work.preset,
      agent_model: omp ? "" : withLevel(work.model, effort),
    },
  };
}

// Find the row that a chat ({engine, profile, model}), a session ({harness, preset,
// model_connection, agent_model}) or a choice ({account, model, effort}) uses.
export function findRow(value, view = store.view) {
  if (!value || !view) return null;
  for (const account of view.accounts) {
    if (value.account && account.id !== value.account) continue;
    for (const row of account.models) {
      const effort = value.account ? (row.id === value.model ? value.effort || "" : null)
        : routeLevel(routeIn(row, value.engine || value.harness), value);
      if (effort !== null) return { account, row, effort };
    }
  }
  return null;
}

/** The name on the Models page of the model that wrote an answer. `id` is what its service calls it, `account` where to look first. */
export function writerName(id, account = "") {
  const accounts = [...store.view?.accounts || []].sort((a, b) => (b.id === account) - (a.id === account));
  const row = accounts.flatMap(item => item.models).find(item => item.model === id || item.id === id);
  return row ? rowName(row) : modelName(id);
}

/** What new chats start with, for a chat that uses `used` now. Null when that is the same model or cannot answer. */
export function otherDefault(used) {
  const { route, ...now } = store.view?.current?.chat || {};
  const found = route && now.account ? findRow(now) : null;
  if (!found || found.account.state !== "ready" || found.account.fix) return null;
  // A message to the default of Eva Native names neither its model nor a sign-in of its own.
  const profile = route.engine === "harness" && /^(?:codex|vp_)/.test(route.profile) ? "" : route.profile || "";
  const same = used.engine === route.engine && (used.profile || "") === profile;
  if (same && levelOf(used.model || "", "") !== null) return null;
  const mine = findRow(used);
  if (mine && mine.account === found.account && mine.row === found.row) return null;
  return { engine: route.engine, profile, name: rowName(found.row) };
}

function routeLevel(route, value) {
  if (!route) return null;
  if (value.engine) {
    // A chat can name every model of Eva Native by its place in Work, too.
    if (value.engine === "harness" && route.engine === "harness" && !value.profile && value.model?.startsWith("lane:")) {
      const level = levelOf(value.model, route.work.preset);
      if (level !== null) return level;
    }
    if (route.profile !== (value.profile || "")) return null;
    return route.engine === value.engine || byAccount(route) ? levelOf(value.model || "", route.model) : null;
  }
  const { work } = route;
  const account = value.model_connection || "";
  // The same account and model, but the person fixed another program for it.
  if (account && route.profile === account && !route.model && work.harness !== value.harness) return "";
  if (!work.harness || work.harness !== value.harness || work.model_connection !== account) return null;
  if (work.harness === "omp") return levelOf(value.preset || "", work.preset);
  return work.preset === (value.preset || "") ? levelOf(value.agent_model || "", work.model) : null;
}

// Turn a row into a finished choice. The first use of a model of an API account saves it there.
export async function takeRow(account, row, effort, program) {
  // A temporary result must be accepted before its switch or level can be saved.
  const made = row.route ? null : await changeModelMenu({ action: "choose", account: account.id, model: row.id, effort });
  if ((effort || "") !== (row.effort || "")) {
    row.effort = effort;
    // A menu that is still on its way was read before this and has the old level.
    store.asking = null;
    const saved = changeModelMenu({ action: "level", account: account.id, model: row.id, effort }).catch(() => {});
    if (made) await saved;
    else saved.then(() => loadMenu({ force: true }));
  }
  if (!row.on) await changeModelMenu({ action: "show", account: account.id, models: [row.id], on: true });
  if (made || !row.on) await loadMenu({ force: true });
  if (!made) return finishPick(account, row, effort, program);
  return { ...finishPick(account, { ...row, route: made.route }, effort, program), fresh: true };
}
