// The Models page: what new chats and sessions start with and what takes over, the accounts, and the
// special settings behind Advanced.
import { accountControls, accountCount, accountDefault } from "./account-row.js";
import { icon, mark, notice } from "./components.js";
import { announce, el, formatDateTime } from "./dom.js";
import { fill, modelMenu } from "./model-menu.js";
import { takeover } from "./model-takeover.js";
import { chatPrograms, startChatsIn } from "./chat-programs.js";
import { changeMenu, loadMenu, menuProblem, menuRefreshing, menuView, refreshMenu, watchMenu } from "./model-store.js";

const PLACES = {
  chat: ["Chats", "chat", () => "New chats start here. Open chats use the model in their message box."],
  work: ["Work sessions", "work", () => menuView()?.next?.work ? "Follows the default for chats, including backups."
    : "Applies to new sessions unless the project has saved settings."],
};

// Before the first account there is no model to choose, so nothing about defaults and bills stands here yet.
const nothingYet = () => Boolean(menuView()) && !menuView().accounts?.length && !Object.values(menuView().current || {}).some(now => now?.account);

// The two pickers at the top.
function defaults(watch) {
  const note = el("p", { class: "field-error", attrs: { role: "alert" } });
  let programs = [];
  // A program whose models stand in the menu needs no row of its own.
  const others = () => {
    const now = menuView()?.current?.chat;
    const listed = new Set((menuView()?.accounts || []).filter(account => !account.found && account.models.length).map(account => account.engine));
    return programs.filter(program => !listed.has(program.id)).map(program => ({
      ...program, active: !now?.account && now?.engine === program.id,
      onPick: async () => {
        note.textContent = "";
        try {
          await startChatsIn(program.id);
          await loadMenu({ force: true });
          announce("New chats start with " + program.name + ".");
        } catch (error) {
          note.textContent = error?.message || "The default could not be saved.";
        }
      },
    }));
  };
  const rows = Object.entries(PLACES).map(([place, [title, symbol, hint]]) => {
    const button = modelMenu({
      id: "models-default-" + place, place, wide: true, programsBelow: true, label: "Default model for " + title.toLowerCase(),
      onPick: async ({ account, model, effort, name }) => {
        note.textContent = "";
        try {
          await changeMenu({ action: "default", place, account, model, effort });
          announce("New " + title.toLowerCase() + " start with " + name + ".");
        } catch (error) {
          note.textContent = error?.message || "The default could not be saved.";
        }
      },
    });
    const about = el("span", { class: "row-meta" });
    const paint = () => {
      const now = menuView()?.current?.[place];
      const account = menuView()?.accounts.find(a => a.id === now?.account);
      const program = account?.engine_label || programs.find(p => p.id === now?.engine)?.name;
      about.textContent = program ? program + " · " + hint() : hint();
      button.update({
        value: now?.account ? { account: now.account, model: now.model, effort: now.effort } : null,
        fallback: { name: now?.label || (menuView() ? "Choose a model" : "Loading…") },
        ...(place === "chat" ? { extra: others() } : {}),
      });
    };
    watch(paint);
    if (place === "chat") chatPrograms().then(found => { programs = found; paint(); }, () => {});
    return el("div", { class: "models-default" },
      el("div", { class: "row-main" }, el("span", { class: "models-default-title" }, icon(symbol), title), about),
      button, place === "chat" ? takeover(watch) : null);
  });
  const block = el("section", { id: "models-defaults", class: "models-block", attrs: { "aria-labelledby": "models-defaults-title" } },
    el("h2", { id: "models-defaults-title", text: "Default model" }), rows, note);
  watch(() => { block.hidden = nothingYet(); });
  return block;
}

// Accounts that need no sign-in panel: Google Cloud, models from the settings file, this computer,
// and the providers that OMP keeps. OMP can have many, so they share one row until it is opened.
function otherAccounts(watch, onVertex) {
  const box = el("div", { class: "rows", id: "models-other-accounts" });
  let key = "";
  watch(() => {
    const accounts = (menuView()?.accounts || []).filter(a => a.id === "google" || a.id === "local" ||
      a.id.startsWith("lane:") || a.id.startsWith("omp:"));
    const next = JSON.stringify(accounts.map(a => [a.id, a.name, a.state, a.detail, a.problem]));
    if (key === next) return;
    key = next;
    const open = Boolean(box.querySelector("#models-omp-accounts")?.open);
    const kept = accounts.filter(a => a.id.startsWith("omp:"));
    const line = account => {
      const row = el("div", { class: "row model-account-row", attrs: { role: "group", "aria-label": account.name } },
        mark(account.state === "ready" ? "ok" : account.state === "sign_in" ? "warn" : "idle"),
        el("div", { class: "row-main" }, accountName(account.name),
          el("span", { class: "row-meta", text: account.kind_label }), accountCount(),
          stateNote(account)));
      return accountControls(row, { id: account.id, label: account.name, first: [useAgain(account)],
        more: [account.id === "google" && el("button", { type: "button", class: "btn sm quiet", text: "Manage",
          attrs: { "aria-label": "Manage " + account.name }, on: { click: onVertex } })] });
    };
    box.replaceChildren(...accounts.filter(a => a.id !== "local" && !kept.includes(a)).map(line),
      localRow(accounts.find(a => a.id === "local")),
      ...(kept.length < 2 ? kept.map(line) : [el("details", { id: "models-omp-accounts", class: "models-omp", open },
        el("summary", { class: "row" }, mark(kept.some(a => a.problem || a.state !== "ready") ? "warn" : "ok"),
          el("div", { class: "row-main" }, el("span", { class: "row-title", text: "Accounts of OMP" }),
            el("span", { class: "row-meta", text: kept.length + " providers listed by OMP" + (kept.some(a => a.problem) ? " · Check provider issues" : "") })), icon("chevron")),
        el("div", { class: "rows" }, kept.map(line)))]));
  });
  return box;
}

const accountName = (name) => el("div", { class: "model-account-name" }, el("span", { class: "row-title", text: name }), accountDefault());

const stateNote = (account) => {
  return account?.detail && !account.problem ? el("span", { class: "row-meta", text: account.detail }) : null;
};

// Its models were turned off in the order, so the account is there but answers nothing.
function useAgain(account) {
  if (account?.state !== "off") return null;
  const button = el("button", { type: "button", class: "btn sm", text: "Use it again", attrs: { "aria-label": "Use " + account.name + " again" }, on: { click: async () => {
    button.disabled = true;
    const off = menuView().next.models.filter(model => !model.on && !model.off_in_file && !account.turned_off.includes(model.id));
    try {
      await changeMenu({ action: "next", off: off.map(model => model.id) });
      announce(account.name + " is used again.");
    } catch (error) {
      button.disabled = false;
      announce(error?.message || "The change could not be saved.");
    }
  } } });
  return button;
}

function localRow(account) {
  const row = el("div", { class: "row model-account-row", attrs: { role: "group", "aria-label": "This computer" } },
    mark(account?.total ? "ok" : "idle"),
    el("div", { class: "row-main" }, accountName("This computer"),
      el("span", { class: "row-meta", text: account?.state === "off" ? account.kind_label : "Models that run here, without an account" }), accountCount(), stateNote(account)));
  return accountControls(row, { id: "local", label: "This computer", first: [useAgain(account)],
    more: [el("a", { class: "btn sm quiet", href: "#/models?tab=local", text: "Open", attrs: { "aria-label": "Open the models of this computer" } })] });
}

// Shown only while the choices of the owner lie over the order of the settings file.
function backToFile(watch) {
  const text = "Forget the order you chose and the models you left out";
  const meta = el("span", { class: "row-meta", text });
  const row = el("button", { type: "button", class: "row models-advanced-link", id: "models-order-reset", on: { click: async () => {
    row.disabled = true;
    try {
      await changeMenu({ action: "reset_next" });
      meta.textContent = text;
      announce("Eva uses the order of the settings file again.");
    } catch (error) {
      meta.textContent = error?.message || "The change could not be saved.";
    }
    row.disabled = false;
  } } }, el("span", { class: "row-main" }, el("span", { class: "row-title", text: "Use the order of the settings file" }), meta));
  watch(() => { row.hidden = !menuView()?.next?.changed; });
  return row;
}

const advancedLink = (href, title, text) => el("a", { class: "row models-advanced-link", href },
  el("span", { class: "row-main" }, el("span", { class: "row-title", text: title }), el("span", { class: "row-meta", text })), icon("forward"));

/** The whole page below its title. `ways` is the list to sign in with. `signIns`, `services`, `attention` and `found` are the live parts of the account modules. */
export function modelsOverview({ ways, signIns, services, attention, found, onVertex, onRefresh, onTransfer }) {
  const watchers = [];
  const watch = (paint) => { watchers.push(paint); paint(); };
  const refresh = el("button", { type: "button", class: "btn sm quiet", id: "models-refresh", on: { click: async () => {
    const problem = await refreshMenu();
    await onRefresh();
    const issue = problem || menuProblem() || ((menuView()?.accounts || []).some(a => a.can_refresh && !a.found && a.problem)
      ? "Some accounts still have issues. Check the notes beside their names." : "");
    problems.replaceChildren(...(issue ? [notice("warn", issue)] : []));
    announce(issue || "The model lists were refreshed.");
  } } });
  const problems = el("div");
  watch(() => {
    const view = menuView();
    const busy = menuRefreshing();
    refresh.disabled = busy;
    fill(refresh, icon("refresh"), el("span", { text: busy ? "Refreshing…" : "Refresh models" }));
    refresh.title = view?.refreshed_at ? "Last done " + formatDateTime(view.refreshed_at * 1000) : "Ask every account which models it has";
    if (menuProblem()) problems.replaceChildren(notice("warn", menuProblem()));
  });
  const intro = el("p", { class: "model-account-intro" });
  watch(() => {
    intro.textContent = nothingYet() ? "Sign in with a plan you already have, add an API key, or use a model on this computer."
      : "A plan has its own limits. OpenRouter, Google Cloud and other APIs bill separately.";
  });
  const page = el("div", { class: "models-page" },
    ways,
    defaults(watch),
    el("section", { class: "models-accounts models-block", attrs: { "aria-labelledby": "models-accounts-title" } },
      el("div", { class: "models-block-head" }, el("h2", { id: "models-accounts-title", text: "Accounts" }), refresh),
      intro,
      problems,
      el("section", { id: "models-needs-sign-in", class: "models-group", attrs: { "aria-label": "Needs sign-in" } },
        el("h3", { text: "Needs sign-in" }), attention),
      signIns, services, otherAccounts(watch, onVertex), found),
    el("details", { id: "models-advanced", class: "models-block models-advanced" },
      el("summary", {}, el("span", { text: "Advanced" }), el("span", { class: "row-meta", text: "Agent programs, presets, moving a setup" }), icon("chevron")),
      el("div", { class: "rows" },
        advancedLink("#/models?tab=agents", "Agent programs", "Which account each program starts with, installing and updating them"),
        advancedLink("#/models?tab=library", "Presets and all models", "Every model in one list, OMP presets and their roles"),
        el("button", { type: "button", class: "row models-advanced-link", id: "models-transfer", on: { click: onTransfer } },
          el("span", { class: "row-main" }, el("span", { class: "row-title", text: "Transfer setup" }),
            el("span", { class: "row-meta", text: "Take models and presets to another computer, or bring them here" })), icon("forward")),
        backToFile(watch))));
  const stop = watchMenu(() => {
    if (!page.isConnected) return stop();
    for (const paint of watchers) paint();
  });
  return page;
}
