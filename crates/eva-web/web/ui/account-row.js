// The right side of one account on the Models page: how many of its models are in the menu, the
// button that changes this, and everything else behind Manage.
import { chip, setMark } from "./components.js";
import { announce, el, formatDateTime } from "./dom.js";
import { openEditModels } from "./model-edit.js";
import { changeMenu, menuView, rowName, watchMenu } from "./model-store.js";
import { takeoverQuestion } from "./takeover-question.js";

const accountOf = (id) => menuView()?.accounts.find(account => account.id === id);

export function modelCount(account) {
  if (!account?.total) return "";
  return account.on === account.total ? account.on + (account.on === 1 ? " model" : " models")
    : account.on + " of " + account.total + " models on";
}

// What new chats and sessions start with is one model. Only the account that holds it says so.
function defaultFor(id) {
  const { chat, work } = menuView()?.current || {};
  const places = [chat?.account === id && "chats", work?.account === id && "Work"].filter(Boolean);
  return places.length ? "Default for " + places.join(" and ") : "";
}

// The model that an account starts with: its main one, or the first that is on.
const mainModel = (account) => account?.state === "ready" && !account.found && !account.fix && account.models.find(model => model.on);

// The question who else may answer belongs where the person pressed. The page can draw the row anew meanwhile.
let pressed = "";

async function makeDefault(row) {
  const account = accountOf(row.dataset.account);
  const model = mainModel(account);
  if (!model) return;
  const problem = row.querySelector(".account-problem");
  try {
    pressed = account.id;
    await changeMenu({ action: "default", place: "chat", account: account.id, model: model.id, effort: model.effort || "" });
    announce("New chats start with " + rowName(model) + ".");
  } catch (error) {
    const text = error?.message || "The default could not be saved.";
    if (problem) problem.textContent = text;
    announce(text);
  }
}

function paint(row) {
  const account = accountOf(row.dataset.account);
  const ready = Boolean(account && !account.found && (account.total || account.can_add || account.can_refresh));
  const holds = defaultFor(row.dataset.account);
  row.classList.toggle("is-default", Boolean(holds));
  const badge = row.querySelector(".account-default");
  if (badge && badge.textContent !== holds) badge.replaceChildren(...(holds ? [chip(holds, "accent")] : []));
  const makes = row.querySelector("[data-make-default]");
  const model = mainModel(account);
  if (makes) {
    makes.hidden = !model || menuView()?.current?.chat?.account === row.dataset.account;
    makes.title = model ? "New chats start with " + rowName(model) + "." : "";
  }
  row.querySelector(".takeover-question")?.remove();
  const asks = pressed === row.dataset.account && menuView()?.current?.chat?.account === row.dataset.account && takeoverQuestion();
  if (asks) row.querySelector(".row-main").append(asks);
  row.querySelector("[data-edit-models]").hidden = !ready;
  const count = row.querySelector(".account-models");
  if (count) count.textContent = ready ? modelCount(account) || "No model yet" : "";
  // What Eva heard when it last asked. A green mark would deny it.
  const problem = row.querySelector(".account-problem");
  const at = account?.checked_at ? formatDateTime(account.checked_at * 1000) : "";
  problem.textContent = account?.problem ? account.problem + (at ? " Last checked " + at.replace(/^(Just|Today|Yesterday)/, w => w.toLowerCase()) + "." : "") : "";
  const sign = row.querySelector(".mark");
  row.sign ??= [...sign.classList].find(name => name !== "mark");
  setMark(sign, account?.problem ? "warn" : row.sign);
  // What repairs it stands in front for as long as it is needed.
  for (const button of row.querySelectorAll("[data-repair]")) {
    const needed = account?.fix === button.dataset.repair;
    const place = row.querySelector(needed ? ".model-account-actions" : ".model-account-more");
    button.className = needed ? "btn sm primary" : "btn sm quiet";
    if (button.parentElement !== place) place[needed ? "prepend" : "append"](button);
  }
}

/** The place for the number of models. `accountControls` fills it. */
export const accountCount = () => el("span", { class: "row-meta account-models" });

/** The place for what this account is the default for. `accountControls` fills it. */
export const accountDefault = () => el("span", { class: "account-default" });

/** A button behind Manage that repairs the account: a new key (`key`) or a new sign-in (`sign_in`). */
export const repairs = (fix, button) => (button.dataset.repair = fix, button);

let waiting = null;

/** Show the account that a chat could not use as soon as it is in `root`, and start what repairs it. Without an `id` nothing waits any more. */
export function repairAccount(root, id, done) {
  waiting?.disconnect();
  if (!id) return;
  let seen = null;
  const look = () => {
    if (!root.isConnected) return waiting.disconnect();
    const row = [...root.querySelectorAll("[data-account]")].find(node => node.dataset.account === id);
    const account = accountOf(id);
    if (!row || !account || row.closest("[inert]")) return;
    done();
    if (seen !== row) {
      seen = row;
      row.scrollIntoView({ block: "center" });
      row.querySelector(".model-account-actions :is(summary, button:not([hidden]))")?.focus({ preventScroll: true });
    }
    // The button can come a moment later, with the rest of what is known about the account.
    const button = row.querySelector(".model-account-actions > [data-repair]");
    if (!button && account.fix) return;
    waiting.disconnect();
    button?.click();
  };
  waiting = new MutationObserver(look);
  waiting.observe(root, { childList: true, subtree: true, attributeFilter: ["inert"] });
  look();
}

/**
 * Give an account row its controls. `first` stays visible, `more` goes behind Manage. The row keeps
 * its number of models up to date for as long as it is on the page.
 */
export function accountControls(row, { id, label, first = [], more = [] }) {
  const edit = el("button", { type: "button", class: "btn sm", text: "Edit models", hidden: true,
    attrs: { "data-edit-models": id, "aria-label": "Edit models · " + label }, on: { click: () => openEditModels(id) } });
  const makes = el("button", { type: "button", class: "btn sm quiet", text: "Make default for chats", hidden: true,
    attrs: { "data-make-default": id }, on: { click: () => makeDefault(row) } });
  const rest = [makes, ...more].filter(Boolean);
  let manage = rest[0];
  if (rest.length > 1) {
    manage = el("details", { class: "model-account-manage" },
      el("summary", { class: "btn sm quiet", text: "Manage", attrs: { "aria-label": "Manage " + label } }),
      el("div", { class: "model-account-more" }, rest));
    const outside = (event) => { if (!manage.contains(event.target)) manage.open = false; };
    manage.addEventListener("toggle", () => {
      document[manage.open ? "addEventListener" : "removeEventListener"]("pointerdown", outside);
    });
    manage.addEventListener("keydown", (event) => {
      if (event.key !== "Escape" || !manage.open) return;
      event.stopPropagation();
      manage.open = false;
      manage.querySelector("summary").focus();
    });
    manage.addEventListener("click", (event) => { if (event.target.closest(".model-account-more button")) manage.open = false; });
  }
  row.dataset.account = id;
  row.querySelector(".row-main").append(el("span", { class: "row-meta account-problem" }));
  row.append(el("div", { class: "model-account-actions" }, first.filter(Boolean), edit, manage));
  paint(row);
  let shown = false;
  const stop = watchMenu(() => {
    shown ||= row.isConnected;
    if (shown && !row.isConnected) return stop();
    paint(row);
  });
  return row;
}
