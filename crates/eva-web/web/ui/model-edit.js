// Edit models: which models of an account stand in the menu. Add custom model: a model ID that no
// list names. Both change the menu on the server at once.
import { announce, el, formatDateTime } from "./dom.js";
import { customSelect, icon } from "./components.js";
import { changeModelMenu, currentSessionRevision, readModelMenu } from "./api.js";
import { fill, modelFacts } from "./model-menu.js";
import { loadMenu, menuView, refreshMenu, rowName } from "./model-store.js";

function dialog(id, title, body, foot) {
  const head = el("div", { class: "dialog-head" }, el("h2", { class: "dialog-title", id: id + "-title", text: title }),
    el("button", { type: "button", class: "btn sm quiet", text: "Done", on: { click: () => root.close() } }));
  const root = el("dialog", { class: "dialog model-edit", id, attrs: { "aria-labelledby": id + "-title" } }, head, body, foot);
  root.addEventListener("close", () => root.remove(), { once: true });
  addEventListener("hashchange", () => root.close(), { once: true });
  document.body.append(root);
  root.showModal();
  return root;
}

const accountName = (account) => account.name + (account.total ? " · " + account.on + " of " + account.total + " on" : "");

// The account to start with: the one named, else the first that has a choice to make.
function firstAccount(accounts, wanted) {
  return accounts.find(a => a.id === wanted) || accounts.find(a => a.total > 1) || accounts[0];
}

export async function openEditModels(wanted = "") {
  document.getElementById("model-edit")?.close();
  const picker = el("div", { class: "model-edit-account" });
  const search = el("input", { type: "search", id: "model-edit-search", placeholder: "Search these models", autocomplete: "off",
    attrs: { "aria-label": "Search these models" }, on: { input: () => draw() } });
  const all = el("button", { type: "button", class: "btn sm", on: { click: () => many(true) } });
  const none = el("button", { type: "button", class: "btn sm", on: { click: () => many(false) } });
  const list = el("div", { class: "model-edit-list", id: "model-edit-list" });
  const status = el("p", { class: "model-edit-status", attrs: { role: "status" } });
  const refresh = el("button", { type: "button", class: "btn sm quiet", on: { click: () => ask() } }, icon("refresh"), el("span", { text: "Refresh this list" }));
  const add = el("button", { type: "button", class: "btn sm quiet", on: { click: () => openAddModel(account?.id, () => load(account?.id)) } },
    icon("plus"), el("span", { text: "Add custom model…" }));
  const root = dialog("model-edit", "Edit models",
    el("div", { class: "dialog-body" },
      el("p", { class: "model-edit-lede", text: "Switch on what you want to see in the model menu. A model that is off still works where it is in use." }),
      picker, el("div", { class: "model-edit-tools" }, search, all, none), list, status),
    el("div", { class: "model-edit-foot" }, refresh, add));
  let account = null;
  const session = currentSessionRevision();
  let version = 0;
  const active = request => root.open && session === currentSessionRevision() && request === version;
  function lock(busy) {
    picker.inert = list.inert = busy;
    search.disabled = add.disabled = refresh.disabled = busy;
    all.disabled = none.disabled = busy;
  }

  async function load(id) {
    const request = ++version;
    lock(true);
    status.textContent = "Loading models…";
    const menu = await loadMenu({ force: true });
    const accounts = menu?.accounts || [];
    const next = firstAccount(accounts, id);
    if (!active(request)) return;
    if (!next) {
      account = null;
      picker.replaceChildren();
      status.textContent = "";
      add.hidden = refresh.hidden = true;
      return fill(list, el("p", { class: "model-menu-note", text: "No account is connected yet. Add one in Models." }));
    }
    const answer = await readModelMenu({ account: next.id }).catch(error => ({ problem: error?.message }));
    if (!active(request)) return;
    account = answer.accounts?.find(a => a.id === next.id) || null;
    lock(false);
    status.textContent = answer.problem || account?.problem || "";
    fill(picker, customSelect({
      id: "model-edit-account", ariaLabel: "Account", value: next.id, wideMenu: true,
      options: accounts.map(a => ({ value: a.id, label: accountName(a), subtitle: a.kind_label })),
      onChange: value => { search.value = ""; load(value); },
    }));
    draw();
  }

  const rows = () => (account?.models || []).filter(row => row.id);
  const matches = () => {
    const words = search.value.toLowerCase().split(/\s+/).filter(Boolean);
    return rows().filter(row => words.every(word => (rowName(row) + " " + row.id + " " + (row.model || "")).toLowerCase().includes(word)));
  };

  function draw() {
    const found = matches();
    const part = search.value.trim() && found.length < rows().length;
    all.textContent = part ? "Switch these on" : "All on";
    none.textContent = part ? "Switch these off" : "All off";
    all.disabled = !found.some(row => !row.on);
    none.disabled = !found.some(row => row.on);
    add.hidden = !account?.can_add;
    refresh.hidden = !account?.can_refresh;
    refresh.title = account?.listed_at ? "Last list: " + formatDateTime(account.listed_at * 1000) : "This list was not read yet.";
    fill(list, found.length ? found.map(line) : el("p", { class: "model-menu-note" },
      rows().length ? "No model fits this search." : account?.can_refresh ? "Eva has not asked for these models yet. " : "This account has no models to choose.",
      !rows().length && account?.can_refresh ? el("button", { type: "button", class: "link", text: "Load the models", on: { click: () => ask() } }) : null));
  }

  function line(row) {
    const box = el("input", { type: "checkbox", checked: row.on, attrs: { role: "switch", "data-model": row.id },
      on: { change: () => save(() => changeModelMenu({ action: "show", account: account.id, models: [row.id], on: box.checked }), () => { row.on = box.checked; }) } });
    const facts = modelFacts(row, account);
    return el("div", { class: "model-edit-row" },
      el("label", {}, box, el("span", { class: "model-switch", attrs: { "aria-hidden": "true" } }),
        el("span", { class: "model-edit-text" }, el("span", { text: rowName(row) }),
          el("small", { text: [rowName(row) === row.model ? "" : row.model, ...facts].filter(Boolean).join(" · ") }))),
      account.can_check ? el("button", { type:"button", class:"btn sm quiet", text:"Check",
        attrs:{ "aria-label":"Check " + rowName(row), "data-check-model":row.id }, on:{click:() => review(row)} }) : null,
      el("button", { type: "button", class: "btn icon sm quiet model-edit-star" + (row.favourite ? " is-on" : ""),
        attrs: { "aria-pressed": String(row.favourite), "aria-label": "Favourite: " + rowName(row) },
        on: { click: () => save(() => changeModelMenu({ action: "favourite", account: account.id, model: row.id, on: !row.favourite }),
          () => { row.favourite = !row.favourite; if (row.favourite) row.on = true; }) } }, icon("star")),
      row.custom ? el("button", { type: "button", class: "btn sm quiet", text: "Remove", attrs: { "aria-label": "Remove " + rowName(row) },
        on: { click: () => save(() => changeModelMenu({ action: "forget", account: account.id, model: row.id }), () => load(account.id)) } }) : null);
  }

  // Listing models often needs no key. Asking one for a short reply is a
  // separate, possibly billable action and never changes the default.
  function review(row) {
    const request = version;
    const id = account.id;
    const name = rowName(row);
    const send = el("button", { type:"button", class:"btn sm primary", text:"Send check", on:{click:async () => {
      if (!active(request) || !send.isConnected) return;
      lock(true);
      status.textContent = "Asking " + name + "…";
      try {
        const answer = await changeModelMenu({action:"check", account:id, model:row.id});
        if (!active(request)) return;
        status.textContent = answer.works ? name + " answered." : name + " · " + (answer.problem || "No answer.");
        await loadMenu({force:true});
      } catch (error) {
        if (active(request)) status.textContent = error?.message || "The check failed.";
      } finally {
        if (active(request)) { lock(false); draw(); }
      }
    } } });
    status.replaceChildren("Send a short request to " + row.id + " with " + account.name + "? The provider may charge for it. ",
      send, " ", el("button", { type:"button", class:"btn sm", text:"Cancel", on:{click:() => { status.textContent = account.problem || ""; }} }));
    send.focus();
  }

  async function save(send, then) {
    const request = version;
    lock(true);
    status.textContent = "";
    try {
      await send();
      if (active(request)) then();
    } catch (error) {
      if (!active(request)) return;
      status.textContent = error?.message || "The change could not be saved.";
    }
    if (!active(request)) return;
    lock(false);
    draw();
    loadMenu({ force: true });
  }

  function many(on) {
    const found = matches();
    const whole = found.length === rows().length;
    save(() => changeModelMenu({ action: "show", account: account.id, models: whole ? [] : found.map(row => row.id), on }),
      () => { for (const row of found) row.on = on || row.favourite && whole; });
  }

  async function ask() {
    const request = version;
    const id = account.id;
    lock(true);
    status.textContent = "Asking for the list…";
    const problem = await refreshMenu({ account: id });
    if (!active(request)) return;
    await load(id);
    if (!active(request + 1) || account?.id !== id) return;
    if (problem) status.textContent = problem;
    else if (!status.textContent) status.textContent = "The list is up to date.";
  }

  await load(wanted);
}

// The address of a model's page on OpenRouter names the model, too.
const modelId = (text, account) => {
  const page = account?.kind === "openrouter" && text.trim().match(/^https:\/\/openrouter\.ai\/([^/?#]+\/[^/?#]+)/i);
  return page ? page[1].replace(/%3a/gi, ":") : text.trim();
};

export function openAddModel(wanted = "", then = null) {
  document.getElementById("model-add")?.close();
  let account = "";
  const input = el("input", { type: "text", id: "model-add-id", autocomplete: "off", attrs: { "aria-label": "Model ID", spellcheck: "false", autocapitalize: "off" },
    on: { input: () => { status.textContent = ""; sync(); }, keydown: event => { if (event.key === "Enter") { event.preventDefault(); if (!add.disabled) save(); } } } });
  const status = el("p", { class: "model-edit-status", attrs: { role: "status" } });
  const hint = el("p", { class: "hint" });
  const check = el("button", { type: "button", class: "btn sm", text: "Check", on: { click: () => run("check") } });
  const add = el("button", { type: "button", class: "btn sm primary", text: "Add model", on: { click: () => save() } });
  const choice = el("div", {});
  const root = dialog("model-add", "Add custom model",
    el("div", { class: "dialog-body" }, choice, el("label", { class: "model-add-field" }, el("span", { text: "Model ID" }), input), hint, status),
    el("div", { class: "model-edit-foot" }, check, add));
  let busy = false;

  const chosen = () => (menuView()?.accounts || []).find(a => a.id === account);
  function sync() {
    const now = chosen();
    const empty = busy || !now || !input.value.trim();
    check.hidden = !now?.can_check;
    check.disabled = add.disabled = empty;
    hint.textContent = !now ? "" : now.can_check ? "Exactly as the provider writes it. Check sends one short question. The provider may charge for it."
      : "Exactly as the provider writes it. Eva finds out whether it works when you use it.";
    input.placeholder = now?.kind === "openrouter" ? "maker/model-name, or its page on OpenRouter" : now?.kind === "google" ? "gemini-model-name" : "model-name";
  }

  async function run(action) {
    busy = true;
    sync();
    status.textContent = action === "check" ? "Asking this model…" : "Adding…";
    try {
      const answer = await changeModelMenu({ action, account, model: modelId(input.value, chosen()) });
      status.textContent = action !== "check" ? "" : answer.works ? "This model answers." : answer.problem || "This model did not answer.";
      return true;
    } catch (error) {
      status.textContent = error?.message || "This did not work. Try again.";
      return false;
    } finally {
      busy = false;
      sync();
    }
  }

  async function save() {
    if (!await run("add")) return;
    await loadMenu({ force: true });
    announce(modelId(input.value, chosen()) + " is in the menu now.");
    root.close();
    then?.();
  }

  loadMenu().then(() => {
    const accounts = (menuView()?.accounts || []).filter(a => a.can_add);
    if (!accounts.length) {
      status.textContent = "Connect an account with a key first. OMP and Google AI plans name their own models.";
      return sync();
    }
    account = firstAccount(accounts, wanted).id;
    fill(choice, customSelect({ id: "model-add-account", ariaLabel: "Account", value: account, wideMenu: true,
      options: accounts.map(a => ({ value: a.id, label: a.name, subtitle: a.kind_label })), onChange: value => { account = value; status.textContent = ""; sync(); } }));
    sync();
    input.focus();
  });
  sync();
}
