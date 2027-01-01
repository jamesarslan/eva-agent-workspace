// One list of every way to a model: a plan, a service with a key, Google Cloud, this computer.
// The same list as /login in the terminal, the first thing on Models and in First steps.
// A key is typed into a hidden field, checked once with its service, and never comes back to the page.
import { ACP_ENGINE_LABELS } from "./agent-model.js";
import { addModelRouterProvider, currentSessionRevision, fetchModelRouter, request } from "./api.js";
import { commandBox, icon, mark } from "./components.js";
import { announce, el } from "./dom.js";
import { defaultNow, firstDefault } from "./local-models.js";
import { action, failure, field, loading, note, row, select, send, sheet, stack, sub } from "./studio.js";

const address = "/api/local/sign-ins";
const chatGptAddress = "/api/local/chatgpt";
const KEY_PREFIXES = ["sk-", "sk_", "gsk_", "xai-", "hf_", "AIza", "AQ.", "fw_", "csk-", "nvapi-", "rqsty-", "b10_", "tgp_"];
const PROGRAM_NAMES = { codex: "Codex", claude: "Claude Code", agy: "Antigravity", ...ACP_ENGINE_LABELS };
let last = { revision: null, report: null };
if (typeof window !== "undefined") {
  window.addEventListener("eva:models-changed", () => { last = { revision: null, report: null }; });
}

export function looksLikeKey(raw) {
  const word = String(raw || "").trim();
  const begins = KEY_PREFIXES.some(begin => word.startsWith(begin)) && word.length >= 12;
  const mixed = word.length >= 28 && /[0-9]/.test(word) && /[A-Za-z]/.test(word);
  return (begins || mixed) && /^[\x21-\x7e]+$/.test(word) && !word.includes("://");
}

function httpsUrl(raw) {
  try {
    const url = new URL(String(raw || ""));
    if (url.protocol === "https:" && !url.username && !url.password) return url.href;
  } catch { /* Invalid URL */ }
  return "";
}

export function allowedChatGptUrl(raw) {
  try {
    const url = new URL(String(raw || ""));
    if (url.username || url.password) return "";
    if (url.protocol === "https:" && url.hostname === "auth.openai.com") return url.href;
    if ((url.protocol === "http:" || url.protocol === "https:") &&
        ["127.0.0.1", "localhost", "[::1]", "::1"].includes(url.hostname)) {
      return url.href;
    }
  } catch { /* Invalid URL */ }
  return "";
}

const extLink = (text, href, cls = "link") =>
  el("a", { class: cls, href, target: "_blank", rel: "noopener noreferrer", text });

const rowNote = (rows, id, direct = "") =>
  direct || (id && Array.isArray(rows) ? rows.find(each => each && each.id === id)?.note || "" : "");

const hit = (one, words) => {
  const text = [one.id, one.name, one.about, one.words].join(" ").toLowerCase();
  return words.every(word => text.includes(word));
};

/** The list. `onPick` gets the row that was taken. Eva without this list, or no answer, shows nothing.
 *  `wanted` is a row that was taken in First steps. It is opened once, as soon as the list is there. */
export function signInList({ onPick, onKey, title = "Sign in", wanted = "", onWanted }) {
  const revision = currentSessionRevision();
  const find = el("input", { type: "search", id: "sign-in-find", placeholder: "Find a plan or a service",
    attrs: { "aria-label": "Find a plan or a service", autocomplete: "off", spellcheck: "false" } });
  const rows = el("div", { class: "sign-in-rows" });
  const said = el("p", { class: "sign-in-status", hidden: true, attrs: { role: "status" } });
  const more = el("button", { type: "button", class: "btn sm quiet", id: "sign-in-more", text: "More ways", on: { click: () => {
    all = true;
    paint();
    rows.querySelector("[data-rare]")?.focus();
  } } });
  const node = el("section", { id: "models-sign-in", class: "models-block sign-in-list", hidden: true, attrs: { "aria-labelledby": "sign-in-title" } },
    el("div", { class: "models-block-head" }, el("h2", { id: "sign-in-title", text: title }), find),
    said, rows, more);
  let all = false;
  let pendingScroll = false;
  let report = last.revision === revision ? last.report : null;
  const say = (text = "", error = false) => {
    said.textContent = text;
    said.hidden = !text;
    said.className = "sign-in-status" + (error ? " is-error" : "");
    said.setAttribute("role", error ? "alert" : "status");
    if (text && node.isConnected && !node.hidden) {
      pendingScroll = false;
      said.scrollIntoView({ block: "nearest" });
    } else {
      pendingScroll = Boolean(text);
    }
  };
  const takePastedKey = () => {
    const pasted = find.value.trim();
    find.value = "";
    find.type = "search";
    say("");
    paint();
    if (!pasted) return;
    const anyKey = (report?.sign_ins || []).find(each => each.kind === "any_key") || { id: "key", name: "Another key", kind: "any_key" };
    if (onKey) onKey(anyKey, pasted, report);
    else openKey(anyKey, { preview: report?.preview === true, initialKey: pasted, rows: report?.sign_ins || [], onAdded: msg => { refresh(); say(msg); } });
  };
  const wipeFind = () => {
    if (!node.isConnected) {
      window.removeEventListener("pagehide", wipeFind);
      window.removeEventListener("hashchange", wipeFind);
    }
    if (find.type === "password") {
      find.value = "";
      find.type = "search";
    }
  };
  if (typeof window !== "undefined") {
    window.addEventListener("pagehide", wipeFind);
    window.addEventListener("hashchange", wipeFind);
  }
  const line = one => el("button", { type: "button", class: "sign-in-row", attrs: { "data-sign-in": one.id, ...(one.rare ? { "data-rare": "" } : {}) },
    on: { click: () => {
      say("");
      if (one.kind === "no") say(one.why, true);
      else onPick(one, report);
    } } },
  mark(one.ready ? "ok" : "idle"),
  el("span", { class: "row-main" }, el("span", { class: "row-title", text: one.name }), el("span", { class: "row-meta", text: one.about })),
  el("span", { class: "sign-in-state", text: one.state }), icon("chevron"));
  function paint() {
    const known = report?.sign_ins || [];
    node.hidden = !known.length;
    const keyLike = looksLikeKey(find.value);
    find.type = keyLike ? "password" : "search";
    if (keyLike) {
      rows.replaceChildren(el("button", {
        type: "button", class: "sign-in-row", attrs: { "data-sign-in": "take-key" },
        on: { click: takePastedKey },
      },
      mark("idle"),
      el("span", { class: "row-main" },
        el("span", { class: "row-title", text: "This is a key. Take it" }),
        el("span", { class: "row-meta", text: "Eva finds its service and keeps it hidden" })),
      el("span", { class: "sign-in-state", text: "check key" }), icon("chevron")));
      more.hidden = true;
      return;
    }
    const words = find.value.toLowerCase().split(/\s+/).filter(Boolean);
    // What somebody already signed in to is no rare way for them.
    const shown = known.filter(one => words.length ? hit(one, words) : all || !one.rare || one.ready);
    const focus = document.activeElement?.dataset?.signIn;
    rows.replaceChildren(...(shown.length ? shown.map(line) : [el("p", { class: "row-meta",
      text: "Nothing here has that name. “Another key” takes a key of a known service, and “Another address” takes any service by its address." })]));
    if (focus) rows.querySelector('[data-sign-in="' + focus + '"]')?.focus({ preventScroll: true });
    more.hidden = all || words.length > 0 || !known.some(one => one.rare && !one.ready);
    if (pendingScroll && node.isConnected && !node.hidden) {
      pendingScroll = false;
      said.scrollIntoView({ block: "nearest" });
    }
  }
  find.addEventListener("input", () => { say(""); paint(); });
  find.addEventListener("keydown", event => {
    if (event.key === "Enter" && looksLikeKey(find.value)) {
      event.preventDefault();
      takePastedKey();
    }
  });
  const refresh = async () => {
    const next = await request(address).catch(() => null);
    if (!Array.isArray(next?.sign_ins) || revision !== currentSessionRevision()) return;
    last = { revision, report: next };
    report = next;
    paint();
    const one = wanted && node.isConnected && report.sign_ins.find(each => each.id === wanted);
    if (one) {
      wanted = "";
      onWanted?.();
      if (one.kind === "no") say(one.why, true);
      else if (!document.querySelector("dialog[open]")) onPick(one, report);
    }
  };
  paint();
  if (typeof fetch === "function") refresh();
  return { node, refresh, say };
}

const freeName = (router, name) => {
  const taken = new Set((router?.routes || []).map(route => route.label?.toLowerCase()));
  let label = name;
  for (let n = 2; taken.has(label.toLowerCase()); n++) label = name + " " + n;
  return label;
};

/** Takes a key for `one`, for the service that a key names by its beginning, or for a service by its address. */
export function openKey(one, { preview = false, initialKey = "", rows = [], onAdded }) {
  const revision = currentSessionRevision();
  const isAddress = one.kind === "address";
  const isAnyKey = one.kind === "any_key";
  const key = el("input", { class: "studio-input", type: "password", id: "sign-in-key", required: true, maxlength: 1024,
    attrs: { autocomplete: "off", autocapitalize: "off", spellcheck: "false" } });
  const addr = isAddress ? el("input", { class: "studio-input", type: "text", id: "sign-in-address", required: true, maxlength: 1024,
    placeholder: "api.example.com/v1",
    attrs: { inputmode: "url", autocomplete: "off", autocapitalize: "off", spellcheck: "false" } }) : null;
  if (addr) {
    addr.addEventListener("input", () => {
      addr.type = looksLikeKey(addr.value) ? "password" : "text";
    });
  }
  let checked = "";
  const forget = () => {
    key.value = checked = "";
    if (addr && looksLikeKey(addr.value)) {
      addr.value = "";
      addr.type = "text";
    }
  };
  const cleanup = () => {
    forget();
    if (typeof window !== "undefined") {
      window.removeEventListener("pagehide", forget);
      window.removeEventListener("hashchange", forget);
    }
  };
  if (typeof window !== "undefined") {
    window.addEventListener("pagehide", forget);
    window.addEventListener("hashchange", forget);
  }
  const pane = sheet(isAnyKey ? "Add a key" : one.name, { center: true, onClose: cleanup });
  const live = () => pane.dialog.open && revision === currentSessionRevision();
  const prefilled = Boolean(initialKey);
  if (initialKey) {
    key.value = initialKey;
    initialKey = "";
  }
  const message = stack();
  const whose = stack();
  let service = isAnyKey ? "" : one.id;
  let serviceAddress = "";
  let serviceName = "";
  let serviceNote = one.note || "";
  let busy = false;
  let primaryBtn = null;
  const cancel = action("Cancel", () => { forget(); pane.close(); });
  const form = el("form", { class: "studio-stack", attrs: { autocomplete: "off" } });
  const work = async (text, job) => {
    if (busy) return;
    busy = true;
    const btn = primaryBtn;
    if (btn) btn.disabled = true;
    form.inert = true;
    message.replaceChildren(loading(text));
    try {
      await job();
    } catch (error) {
      if (live()) message.replaceChildren(note(failure(error), "error"));
    }
    busy = false;
    if (btn) btn.disabled = false;
    form.inert = false;
  };

  function showAddress() {
    pane.name.textContent = one.name;
    message.replaceChildren();
    const checkAddr = action("Check the address", () => form.requestSubmit(), "primary");
    primaryBtn = checkAddr;
    form.onsubmit = event => {
      event.preventDefault();
      const typed = addr.value.trim();
      if (preview || !typed) return;
      if (looksLikeKey(typed)) {
        addr.value = "";
        addr.type = "text";
        message.replaceChildren(note("That looks like a key. The address comes first, and Eva asks for the key hidden.", "error"));
        addr.focus();
        return;
      }
      work("Checking the address…", async () => {
        const found = await send(address + "/check", { id: "address", address: typed, key: "" });
        if (!live()) return;
        message.replaceChildren();
        serviceAddress = found.base_url || typed;
        serviceName = found.name || typed;
        serviceNote = rowNote(rows, found.id, found.note || one.note || "");
        if (found.needs_key === false && Array.isArray(found.models) && found.models.length) {
          showKeyChoice(found);
          return;
        }
        showKeyForm();
      });
    };
    form.replaceChildren(...[
      one.note ? note(one.note, "warn") : null,
      field("Address", addr, "As its documentation gives it for programs that speak like OpenAI, for example api.example.com/v1."),
    ].filter(Boolean));
    pane.foot.replaceChildren(cancel, checkAddr);
    if (preview) {
      checkAddr.disabled = addr.disabled = true;
      message.replaceChildren(note("Preview only. In Eva, the address is checked and any key is kept in the vault of her computer."));
    }
    addr.focus();
  }

  function showKeyChoice(found) {
    pane.name.textContent = found.name || serviceName || one.name;
    message.replaceChildren();
    const wantKey = action("It wants a key for answers", () => showKeyForm(), "primary");
    const noKey = action("It needs no key", () => choose(found, { keyless: true }));
    const back = action("Back", () => showAddress());
    primaryBtn = wantKey;
    form.onsubmit = event => { event.preventDefault(); wantKey.click(); };
    form.replaceChildren(...[
      serviceNote ? note(serviceNote, "warn") : null,
      sub((found.name || serviceName) + " shows its models without a key."),
      row(wantKey, noKey),
    ].filter(Boolean));
    pane.foot.replaceChildren(back, cancel);
    wantKey.focus();
  }

  function showKeyForm() {
    pane.name.textContent = isAnyKey ? "Add a key" : (serviceName || one.name);
    message.replaceChildren();
    whose.replaceChildren();
    const go = action("Check the key", () => form.requestSubmit(), "primary");
    primaryBtn = go;
    const keyPage = !isAddress ? httpsUrl(one.page) : "";
    const shownNote = serviceNote || one.note || "";
    form.onsubmit = event => {
      event.preventDefault();
      const typed = key.value.trim();
      if (preview || !typed) return;
      work("Asking the service…", async () => {
        const payload = isAddress ? { id: "address", address: serviceAddress, key: typed } : { id: service, key: typed };
        const found = await send(address + "/check", payload);
        if (!live()) return;
        message.replaceChildren();
        if (found.whose) {
          const whoseNote = stack();
          const pick = select("Whose key is it?", [["", "Choose the service"], ...found.whose.map(each => [each.id, each.name])], "",
            id => {
              service = id;
              const n = rowNote(rows, id);
              whoseNote.replaceChildren(...(n ? [note(n, "warn")] : []));
            });
          whose.replaceChildren(field("Whose key is it?", pick, "The key does not say it, and Eva shows it to nobody else."), whoseNote);
          pick.focus();
          return;
        }
        checked = typed;
        key.value = "";
        choose(found, { keyless: false });
      });
    };
    form.replaceChildren(...[
      one.ready && one.kind === "key" ? row(sub("A key of " + one.name + " is here already. A new one becomes one more account.")) : null,
      shownNote ? note(shownNote, "warn") : null,
      isAnyKey ? sub("Eva knows many services by how their keys begin. Otherwise she asks you.") : null,
      isAddress ? sub("Address: " + serviceAddress) : null,
      field("Key", key, "Eva checks it once with the service, keeps it in the vault of her computer and never shows it again."),
      keyPage ? extLink("Get a key from " + one.name, keyPage) : null,
      whose,
    ].filter(Boolean));
    pane.foot.replaceChildren(...(isAddress ? [action("Back", () => { forget(); showAddress(); }), cancel, go] : [cancel, go]));
    if (preview) {
      go.disabled = key.disabled = true;
      message.replaceChildren(note("Preview only. In Eva, the key is checked with the service and kept in the vault of her computer."));
    }
    (prefilled && !preview && !isAddress ? go : key).focus();
  }

  // The service took the key or answered without one. Only now is something kept, with the model that the person picks.
  function choose(found, { keyless = false } = {}) {
    pane.name.textContent = found.name || serviceName || one.name;
    message.replaceChildren();
    const warnNote = rowNote(rows, found.id, found.note || "") || serviceNote || "";
    const model = select("Model", found.models.map(id => [id, id]), found.models[0]);
    model.id = "sign-in-model";
    const save = action("Use this model", () => work(keyless ? "Saving the account…" : "Keeping the key…", async () => {
      const router = await fetchModelRouter();
      const label = freeName(router, found.name);
      const added = await addModelRouterProvider({ label, provider: found.provider, base_url: found.base_url, model: model.value,
        keyless, ...(keyless ? {} : { api_key: checked }), reasoning_effort: "auto", ...firstDefault(router) });
      forget();
      announce(label + " is ready.");
      pane.close();
      onAdded?.("Added " + label + " with " + model.value + ". " + defaultNow(added.set_default));
    }), "primary");
    primaryBtn = save;
    const countText = found.models.length === 1 ? "It has one model." : "It has " + found.models.length + " models.";
    form.replaceChildren(...[
      warnNote ? note(warnNote, "warn") : null,
      sub(found.name + (keyless ? " needs no key. " : " takes this key. ") + countText),
      field("Model", model, "You can add more models of this account later."),
    ].filter(Boolean));
    form.onsubmit = event => { event.preventDefault(); save.click(); };
    pane.foot.replaceChildren(cancel, save);
    model.focus();
  }

  pane.body.append(form, message);
  if (isAddress) showAddress();
  else showKeyForm();
}

/** ChatGPT in two ways: Eva's own sign-in at OpenAI, or through Codex. */
export function openChatGpt(one, { preview = false, codexAccounts = [], onUseModel, onCodexUse, onCodexSignIn, onCodexAdd, onCodexSignOut, onChanged }) {
  const revision = currentSessionRevision();
  let waitingId = "";
  let pollTimer = 0;
  let view = "main";
  let busy = false;
  let ownAccounts = Array.isArray(one.own) ? one.own.map(a => ({ ...a })) : [];
  let meta = { button: "Continue with ChatGPT", using: "Using ChatGPT plan", manage: "" };

  const stopWaiting = (cancelRemote = false) => {
    const pasted = pane.body.querySelector("#chatgpt-return");
    if (pasted) pasted.value = "";
    if (pollTimer) {
      clearTimeout(pollTimer);
      pollTimer = 0;
    }
    const id = waitingId;
    waitingId = "";
    if (cancelRemote && id) {
      request(chatGptAddress + "/sign-in/" + encodeURIComponent(id), {
        method: "DELETE", keepalive: true, suppressUnauthorized: true,
      }).catch(() => {});
    }
  };
  const onPageHide = () => stopWaiting(true);
  if (typeof window !== "undefined") window.addEventListener("pagehide", onPageHide);
  const pane = sheet("ChatGPT", { center: true, onClose: () => {
    stopWaiting(true);
    if (typeof window !== "undefined") window.removeEventListener("pagehide", onPageHide);
  } });
  const live = () => pane.dialog.open && revision === currentSessionRevision();
  const message = stack();

  const complianceNodes = ({ label, afterSignIn, using, welcome, manage }) => {
    const usingText = using || meta.using || "Using ChatGPT plan";
    const manageHref = httpsUrl(manage || meta.manage);
    return [
      afterSignIn ? note("You are signed in as " + label + ". " + usingText + ".", "ok") : sub(usingText),
      welcome ? el("p", { class: "studio-sub", text: welcome }) : null,
      manageHref ? extLink("Manage usage", manageHref) : null,
    ].filter(Boolean);
  };

  async function showModels(account, { afterSignIn = false, welcome = "", manage = "", modelsProblem = "", again = false } = {}) {
    view = "models";
    const label = account.label || "ChatGPT";
    pane.name.textContent = label;
    message.replaceChildren();
    const back = action("Back", () => showMain());
    const close = action("Close", () => pane.close());
    const paint = (usingText, manageRaw, ...items) => {
      pane.body.replaceChildren(stack(...complianceNodes({ label, afterSignIn, using: usingText, welcome, manage: manageRaw }), ...items), message);
    };
    paint(meta.using, manage, loading("Loading models…"));
    pane.foot.replaceChildren(back, close);
    try {
      const data = await request(chatGptAddress + "/models?account=" + encodeURIComponent(account.id) + (again ? "&again=true" : ""));
      if (!live() || view !== "models") return;
      if (data?.using) meta.using = data.using;
      if (data?.manage) meta.manage = data.manage;
      const shownUsing = data?.using || meta.using;
      const shownManage = data?.manage || manage || meta.manage;
      const list = Array.isArray(data?.models) ? data.models : [];
      if (!list.length) {
        const retry = action("Try again", () => showModels(account, { afterSignIn, welcome, manage: shownManage, again: true }));
        const useDefault = onUseModel ? action("Use default model", () => {
          const issue = onUseModel("harness", "lane:" + account.id, "");
          if (issue) message.replaceChildren(note(issue, "error"));
          else pane.close();
        }, "primary") : null;
        paint(shownUsing, shownManage, note(modelsProblem || "No models were listed for this account yet.", "error"), row(...[useDefault, retry].filter(Boolean)));
        (useDefault || retry).focus();
        return;
      }
      const model = select("Model", list.map(m => [m.lane || ("lane:" + account.id + "/" + m.id), m.label || m.id]),
        list[0].lane || ("lane:" + account.id + "/" + list[0].id));
      model.id = "sign-in-model";
      const useBtn = action("Use this model", () => {
        const issue = onUseModel?.("harness", model.value, "");
        if (issue) message.replaceChildren(note(issue, "error"));
        else pane.close();
      }, "primary");
      paint(shownUsing, shownManage, field("Model", model));
      pane.foot.replaceChildren(back, close, useBtn);
      model.focus();
    } catch (error) {
      if (!live() || view !== "models") return;
      const retry = action("Try again", () => showModels(account, { afterSignIn, welcome, manage, again: true }));
      const useDefault = onUseModel ? action("Use default model", () => {
        const issue = onUseModel("harness", "lane:" + account.id, "");
        if (issue) message.replaceChildren(note(issue, "error"));
        else pane.close();
      }, "primary") : null;
      paint(meta.using, manage, note(modelsProblem || failure(error), "error"), row(...[useDefault, retry].filter(Boolean)));
      (useDefault || retry).focus();
    }
  }

  function showOwnFailure(text, body) {
    view = "failed";
    message.replaceChildren();
    const retry = action("Try again", () => startOwn(body), "primary");
    const back = action("Back", () => showMain());
    pane.body.replaceChildren(stack(note(text, "error")), message);
    pane.foot.replaceChildren(back, retry);
    retry.focus();
  }

  async function finishOwn(result, body) {
    if (!result || result.ok !== true || !result.account) {
      showOwnFailure(result?.problem || "Sign-in did not finish. Try again.", body);
      return;
    }
    const account = result.account;
    const at = ownAccounts.findIndex(a => a.id === account.id);
    if (at >= 0) ownAccounts[at] = account;
    else ownAccounts.push(account);
    if (result.manage) meta.manage = result.manage;
    const label = account.label || "ChatGPT";
    onChanged?.("Signed in to ChatGPT as " + label + ".");
    if (!account.uses_plan) {
      view = "no-plan";
      message.replaceChildren();
      const allow = action("Let Eva use the plan", () => startOwn({ account: account.id, turn_on: true }), "primary");
      const close = action("Close", () => pane.close());
      pane.body.replaceChildren(stack(note("You are signed in as " + label + ", and Eva may not use the plan.", "warn")), message);
      pane.foot.replaceChildren(close, allow);
      allow.focus();
      return;
    }
    await showModels(account, {
      afterSignIn: true,
      welcome: result.welcome || "",
      manage: result.manage || meta.manage,
      modelsProblem: result.models_problem || "",
    });
  }

  async function startOwn(body = {}) {
    if (busy || preview) return;
    stopWaiting(true);
    busy = true;
    view = "starting";
    message.replaceChildren(loading("Starting sign-in…"));
    const payload = {};
    if (body.account) payload.account = body.account;
    if (body.turn_on) payload.turn_on = true;
    try {
      const begun = await send(chatGptAddress + "/sign-in", payload);
      if (!live()) {
        if (begun?.id) request(chatGptAddress + "/sign-in/" + encodeURIComponent(begun.id), { method: "DELETE", keepalive: true, suppressUnauthorized: true }).catch(() => {});
        return;
      }
      const openUrl = allowedChatGptUrl(begun?.open);
      if (!begun?.id || !openUrl) {
        if (begun?.id) request(chatGptAddress + "/sign-in/" + encodeURIComponent(begun.id), { method: "DELETE", keepalive: true, suppressUnauthorized: true }).catch(() => {});
        busy = false;
        showOwnFailure("Eva returned an unexpected sign-in address. Try again.", body);
        return;
      }
      busy = false;
      view = "waiting";
      waitingId = begun.id;
      message.replaceChildren();
      const openLink = extLink(meta.button || "Continue with ChatGPT", openUrl, "studio-action primary");
      const cancelWait = action("Cancel", () => { stopWaiting(true); showMain(); });
      const id = begun.id;
      const manual = begun.paste_return && window.isSecureContext;
      const waiting = loading("Waiting for your browser…");
      const paste = () => {
        const input = el("input", { id: "chatgpt-return", class: "studio-input", type: "password",
          placeholder: "Paste the complete return address", maxlength: 15000,
          attrs: { autocomplete: "off", autocapitalize: "off", spellcheck: "false" } });
        const finish = action("Finish sign-in", async () => {
          if (!live() || waitingId !== id || finish.disabled) return;
          const link = input.value.trim();
          input.value = "";
          finish.disabled = true;
          let address;
          try { address = new URL(link); } catch { /* Show the same hint for every invalid address. */ }
          if (address?.protocol !== "http:" || address.host !== "127.0.0.1:" + begun.port ||
              address.pathname !== "/auth/callback" || !link.startsWith(address.origin + address.pathname + "?")) {
            message.replaceChildren(note("Copy the full address of the last page, including the part after the question mark.", "error"));
            input.focus();
            return;
          }
          input.disabled = true;
          message.replaceChildren();
          try {
            await send(chatGptAddress + "/sign-in/" + encodeURIComponent(id) + "/return", { link });
            if (!live() || waitingId !== id) return;
            box.replaceChildren(sub("Return address received. Checking with OpenAI…"));
            waiting.hidden = true;
          } catch {
            if (!live() || waitingId !== id) return;
            input.disabled = false;
            message.replaceChildren(note("Eva could not accept this address. Copy it from the latest sign-in tab, or cancel and start again.", "error"));
            input.focus();
          }
        });
        finish.disabled = true;
        input.addEventListener("input", () => { finish.disabled = !input.value.trim(); });
        input.addEventListener("keydown", event => {
          if (event.key === "Enter") { event.preventDefault(); finish.click(); }
        });
        const box = stack(
          sub("If the next tab cannot reach 127.0.0.1, copy its full address and paste it here. Only use the tab you just opened. Keep this address private."),
          field("Return address", input), row(finish),
        );
        return box;
      };
      pane.body.replaceChildren(stack(
        sub("Sign in with OpenAI in a new tab. Keep this window open."),
        row(openLink),
        manual ? (begun.elsewhere ? paste() : el("details", {}, el("summary", { text: "Signing in from another device?" }), paste()))
          : begun.elsewhere ? note(begun.elsewhere, "warn") : null,
        waiting,
      ), message);
      pane.foot.replaceChildren(cancelWait);
      openLink.focus();

      const poll = async () => {
        if (!live() || waitingId !== id) return;
        try {
          const status = await request(chatGptAddress + "/sign-in/" + encodeURIComponent(id));
          if (!live() || waitingId !== id) return;
          if (status?.waiting === false) {
            waitingId = "";
            pollTimer = 0;
            await finishOwn(status.result, body);
            return;
          }
        } catch (error) {
          if (!live() || waitingId !== id) return;
          waitingId = "";
          pollTimer = 0;
          showOwnFailure(failure(error), body);
          return;
        }
        if (live() && waitingId === id) pollTimer = setTimeout(poll, 1000);
      };
      pollTimer = setTimeout(poll, 1000);
    } catch (error) {
      busy = false;
      if (live()) showOwnFailure(failure(error), body);
    }
  }

  function confirmOwnSignOut(acc) {
    view = "confirm";
    message.replaceChildren();
    const label = acc.label || "ChatGPT";
    const stay = action("Stay signed in", () => showMain());
    const confirm = action("Sign out", async () => {
      if (busy) return;
      busy = true;
      stay.disabled = confirm.disabled = true;
      message.replaceChildren(loading("OpenAI ends the sign-in…"));
      try {
        const done = await send(chatGptAddress + "/sign-out", { account: acc.id });
        if (live()) pane.close();
        onChanged?.(done?.says || "Signed out of " + label + ".");
      } catch (error) {
        if (live()) {
          message.replaceChildren(note(failure(error), "error"));
          stay.disabled = confirm.disabled = false;
          stay.focus();
        }
      }
      busy = false;
    }, "danger");
    pane.body.replaceChildren(stack(el("p", { text: "Sign out of " + label + "? Only Eva is signed out, here and at OpenAI." }), message));
    pane.foot.replaceChildren(stay, confirm);
    stay.focus();
  }

  async function removeOwnAccount(acc) {
    if (busy || preview) return;
    busy = true;
    message.replaceChildren(loading("Removing account…"));
    try {
      const done = await send(chatGptAddress + "/sign-out", { account: acc.id, remove: true });
      ownAccounts = ownAccounts.filter(a => a.id !== acc.id);
      onChanged?.(done?.says || "Removed " + (acc.label || "account") + ".");
      if (live()) showMain();
    } catch (error) {
      if (live()) message.replaceChildren(note(failure(error), "error"));
    }
    busy = false;
  }

  function confirmCodexSignOut(acc) {
    view = "confirm";
    message.replaceChildren();
    const warning = acc.id === "" || acc.computer
      ? "Codex on this computer is signed out too, in every program."
      : "Sign out of “" + acc.label + "”? You can sign in again later.";
    const cancel = action("Cancel", () => showMain());
    const confirm = action("Sign out", async () => {
      if (busy) return;
      busy = true;
      cancel.disabled = confirm.disabled = true;
      message.replaceChildren(loading("Signing out…"));
      try {
        await onCodexSignOut(acc);
        if (live()) pane.close();
      } catch (error) {
        if (live()) {
          message.replaceChildren(note(failure(error), "error"));
          cancel.disabled = confirm.disabled = false;
          cancel.focus();
        }
      }
      busy = false;
    }, "danger");
    pane.body.replaceChildren(stack(el("p", { text: warning }), message));
    pane.foot.replaceChildren(cancel, confirm);
    cancel.focus();
  }

  function showMain() {
    view = "main";
    pane.name.textContent = "ChatGPT";
    message.replaceChildren();
    const content = stack();
    if (one.note) content.append(note(one.note, "warn"));
    const hasOwnSignedIn = ownAccounts.some(a => a.signed_in);
    const total = ownAccounts.length + codexAccounts.length;
    if (!total) content.append(sub("How do you want to sign in to ChatGPT?"));
    let firstFocus = null;
    if (total) {
      const list = el("div", { class: "sign-in-ready-list" });
      for (const acc of ownAccounts) {
        const label = acc.label || "ChatGPT";
        const detail = acc.ready ? "Eva’s own sign-in" : acc.signed_in ? "OpenAI asks you once more" : "Signed out";
        const buttons = [];
        if (acc.ready) {
          const pick = action("Choose a model", () => showModels(acc), !firstFocus ? "primary" : "");
          if (total > 1) pick.setAttribute("aria-label", "Choose a model of " + label);
          if (preview) pick.disabled = true;
          firstFocus ||= pick;
          const out = action("Sign out", () => confirmOwnSignOut(acc), "quiet");
          out.setAttribute("aria-label", "Sign out " + label);
          if (preview) out.disabled = true;
          buttons.push(pick, out);
        } else if (acc.signed_in) {
          const allow = action("Let Eva use the plan", () => startOwn({ account: acc.id, turn_on: true }), !firstFocus ? "primary" : "");
          if (preview) allow.disabled = true;
          firstFocus ||= allow;
          const out = action("Sign out", () => confirmOwnSignOut(acc), "quiet");
          out.setAttribute("aria-label", "Sign out " + label);
          if (preview) out.disabled = true;
          buttons.push(allow, out);
        } else {
          const again = action("Sign in again", () => startOwn({ account: acc.id }), !firstFocus ? "primary" : "");
          again.setAttribute("aria-label", "Sign in again as " + label);
          if (preview) again.disabled = true;
          firstFocus ||= again;
          const rm = action("Remove", () => removeOwnAccount(acc), "quiet");
          rm.setAttribute("aria-label", "Remove " + label);
          if (preview) rm.disabled = true;
          buttons.push(again, rm);
        }
        list.append(el("div", { class: "sign-in-ready-row" },
          el("div", { class: "sign-in-ready-main" },
            el("span", { class: "sign-in-ready-label", text: label }),
            sub(detail)),
          row(...buttons)));
      }
      for (const acc of codexAccounts) {
        const label = acc.label || (acc.id === "" ? "This computer" : "Codex");
        const use = action("Use it", () => { pane.close(); onCodexUse?.(); }, !firstFocus ? "primary" : "");
        if (total > 1) use.setAttribute("aria-label", "Use " + label);
        firstFocus ||= use;
        const out = action("Sign out", () => confirmCodexSignOut(acc), "quiet");
        out.setAttribute("aria-label", "Sign out " + label);
        list.append(el("div", { class: "sign-in-ready-row" },
          el("div", { class: "sign-in-ready-main" },
            el("span", { class: "sign-in-ready-label", text: label }),
            sub("Through Codex")),
          row(use, out)));
      }
      content.append(list);
    }

    const browserLabel = hasOwnSignedIn ? "Add another account" : "Sign in with your browser";
    const browserBtn = action(browserLabel, () => startOwn({}), !firstFocus ? "primary" : "");
    if (preview) browserBtn.disabled = true;
    firstFocus ||= browserBtn;
    const codexBtn = action("Through Codex", () => {
      pane.close();
      (codexAccounts.length ? onCodexAdd : onCodexSignIn)?.();
    });
    if (preview) codexBtn.disabled = true;

    const waysBox = el("div", { class: "sign-in-ready-list" },
      el("div", { class: "sign-in-way" }, browserBtn, sub("Eva’s own sign-in at OpenAI")),
      el("div", { class: "sign-in-way" }, codexBtn, sub(codexAccounts.length ? "Add another account through Codex" : "OpenAI’s program keeps the sign-in")));
    content.append(waysBox);
    if (preview) message.append(note("Preview only. In Eva, this signs in to ChatGPT in your browser or through Codex."));
    const close = action("Close", () => pane.close());
    pane.body.replaceChildren(content, message);
    pane.foot.replaceChildren(close);
    (preview ? close : firstFocus).focus();
  }

  showMain();
  if (!preview && typeof fetch === "function") {
    request(chatGptAddress).then(data => {
      if (!live() || !data) return;
      if (data.button) meta.button = data.button;
      if (data.using) meta.using = data.using;
      if (data.manage) meta.manage = data.manage;
      if (Array.isArray(data.accounts) && view === "main" && JSON.stringify(data.accounts) !== JSON.stringify(ownAccounts)) {
        ownAccounts = data.accounts;
        showMain();
      }
    }).catch(() => {});
  }
}

// Chat takes a program only when the daemon says that it is here, so it asks again.
function tellChat() {
  const event = new CustomEvent("eva:programs-changed", { detail: {} });
  window.dispatchEvent(event);
  return event.detail.read;
}

/** Sheet for an agent that speaks ACP: install steps or sign-in command, check, and use in Chat. */
export function openAcpProgram(one, { preview = false, onUse, onRefresh }) {
  const revision = currentSessionRevision();
  const pane = sheet(one.name, { center: true });
  const live = () => pane.dialog.open && revision === currentSessionRevision();
  const message = stack();
  let installed = Boolean(one.installed);
  let status = one.sign_in === "signed_in" || one.ready === true
    ? "signed_in"
    : one.sign_in === "signed_out"
      ? "signed_out"
      : installed ? "not_checked" : "missing";
  let busy = false;

  async function recheck() {
    if (busy || preview) return;
    busy = true;
    const buttons = [...pane.foot.querySelectorAll("button")];
    for (const btn of buttons) btn.disabled = true;
    message.replaceChildren(loading("Checking " + one.name + "…"));
    try {
      const res = await send("/api/local/agent-profiles", { action: "host", agent: one.agent, recheck: true });
      if (!live()) return;
      busy = false;
      onRefresh?.();
      tellChat();
      if (res?.installed === false || res?.sign_in === "missing") {
        installed = false;
        status = "missing";
        render(note(one.name + " is not on this computer yet.", "warn"));
        return;
      }
      installed = true;
      if (res?.sign_in === "signed_in") {
        status = "signed_in";
        render(note(one.name + " is signed in.", "ok"));
      } else if (res?.sign_in === "signed_out") {
        status = "signed_out";
        render(note(one.name + " is not signed in.", "warn"));
      } else {
        status = res?.sign_in || "unclear";
        render(note(res?.said || (one.name + " did not give a clear answer. You can still try it or check again."), "warn"));
      }
    } catch (error) {
      if (!live()) return;
      busy = false;
      for (const btn of buttons) btn.disabled = false;
      message.replaceChildren(note(failure(error), "error"));
    }
  }

  function render(statusNode = null) {
    message.replaceChildren(...(statusNode ? [statusNode] : []));
    const content = stack();
    if (one.note) content.append(note(one.note, "warn"));
    const close = action("Close", () => pane.close());
    if (!installed) {
      content.append(sub(one.name + " is not on this computer yet."));
      if (one.install) {
        content.append(sub("Run the vendor’s command in a terminal on this computer, then check again."), commandBox(one.install));
      } else {
        content.append(sub("Its vendor has an installer for it. Install it, then check again."));
      }
      const page = httpsUrl(one.install_page);
      if (page) content.append(extLink("How to install " + one.name, page));
      const checkAgain = action("Check again", recheck, "primary");
      if (preview) {
        checkAgain.disabled = true;
        message.append(note("Preview only. In Eva, this checks whether " + one.name + " is installed."));
      }
      pane.body.replaceChildren(content, message);
      pane.foot.replaceChildren(close, checkAgain);
      (preview ? close : checkAgain).focus();
      return;
    }

    if (!statusNode) {
      if (status === "signed_in") content.append(sub(one.name + " is signed in."));
      else if (status === "signed_out") content.append(sub(one.name + " is not signed in."));
      else content.append(sub(one.name + " is on this computer."));
    }
    if (one.login) content.append(sub("Sign in with:"), commandBox(one.login));
    if (one.inside) content.append(sub("Type " + one.inside + " in it to sign in, and leave it when you are done."));
    if (one.preset) {
      content.append(row(el("a", {
        class: "studio-action",
        href: "#/terminal?preset=" + encodeURIComponent(one.preset),
        text: "Open in Terminal",
        on: { click: () => pane.close() },
      })));
    }
    if (status === "signed_in" && one.logout) {
      content.append(el("details", { class: "studio-details" },
        el("summary", { text: "Sign out" }),
        stack(commandBox(one.logout), one.inside_out ? sub("Type " + one.inside_out + " in it.") : null)));
    }
    const checkBtn = action("Check the sign-in", recheck, status === "signed_out" ? "primary" : "");
    if (preview) checkBtn.disabled = true;
    const useBtn = status !== "signed_out" && onUse && !preview ? action("Use it", async () => {
      if (busy) return;
      busy = checkBtn.disabled = useBtn.disabled = true;
      try {
        await tellChat();
      } finally {
        busy = checkBtn.disabled = useBtn.disabled = false;
      }
      if (!live()) return;
      const issue = onUse(one.agent);
      if (issue) message.replaceChildren(note(issue, "error"));
      else pane.close();
    }, "primary") : null;
    if (preview) message.append(note("Preview only. In Eva, this checks the sign-in or opens " + one.name + " in Chat."));
    pane.body.replaceChildren(content, message);
    pane.foot.replaceChildren(...[close, checkBtn, useBtn].filter(Boolean));
    (useBtn || (preview ? close : checkBtn)).focus();
  }

  render();
}

/** Small sheet for a row that is already ready: use it, add another, or sign out / take the key away. */
export function openReady(one, { accounts = [], onUse, onAnother, onSignOut }) {
  const revision = currentSessionRevision();
  const pane = sheet(one.name, { center: true });
  const live = () => pane.dialog.open && revision === currentSessionRevision();
  const isProgram = one.kind === "program";
  const anotherLabel = one.kind === "key" ? "Put in another key" : "Sign in with another account";
  const removeLabel = isProgram ? "Sign out" : "Take the key away";
  const programName = PROGRAM_NAMES[one.agent] || one.name;
  const message = stack();
  let busy = false;

  const confirmSignOut = account => {
    message.replaceChildren();
    const warning = account.id === "" || account.computer
      ? programName + " on this computer is signed out too, in every program."
      : "Sign out of “" + account.label + "”? You can sign in again later.";
    const cancel = action("Cancel", () => showMain());
    const confirm = action("Sign out", async () => {
      if (busy) return;
      busy = true;
      cancel.disabled = confirm.disabled = true;
      message.replaceChildren(loading("Signing out…"));
      try {
        await onSignOut(account);
        if (live()) pane.close();
      } catch (error) {
        if (live()) {
          message.replaceChildren(note(failure(error), "error"));
          cancel.disabled = confirm.disabled = false;
          cancel.focus();
        }
      }
      busy = false;
    }, "danger");
    pane.body.replaceChildren(stack(el("p", { text: warning }), message));
    pane.foot.replaceChildren(cancel, confirm);
    cancel.focus();
  };

  const triggerRemove = account => {
    if (isProgram) return confirmSignOut(account);
    pane.close();
    onSignOut(account);
  };

  const showMain = () => {
    message.replaceChildren();
    const use = action("Use it", () => { pane.close(); onUse(); }, "primary");
    const another = action(anotherLabel, () => { pane.close(); onAnother(); });
    const content = stack();
    if (one.note) content.append(note(one.note, "warn"));
    if (one.state) content.append(sub(one.state));
    if (accounts.length > 1) {
      content.append(row(use, another));
      const list = el("div", { class: "sign-in-ready-list" });
      for (const account of accounts) {
        const label = account.label || (account.id === "" ? programName + " on this computer" : one.name);
        const btn = action(removeLabel, () => triggerRemove(account), "quiet");
        btn.setAttribute("aria-label", removeLabel + " " + label);
        list.append(el("div", { class: "sign-in-ready-row" },
          el("span", { class: "sign-in-ready-label", text: label }), btn));
      }
      content.append(list);
    } else if (accounts.length === 1) {
      content.append(row(use, another, action(removeLabel, () => triggerRemove(accounts[0]), "quiet")));
    } else if (isProgram) {
      const fallback = { id: "", label: programName, computer: true };
      content.append(row(use, another, action(removeLabel, () => triggerRemove(fallback), "quiet")));
    } else {
      content.append(row(use, another), sub("This key comes from eva.toml or a variable of this computer. Take it away there."));
    }
    pane.body.replaceChildren(content, message);
    pane.foot.replaceChildren(action("Close", () => pane.close()));
    use.focus();
  };

  showMain();
}
