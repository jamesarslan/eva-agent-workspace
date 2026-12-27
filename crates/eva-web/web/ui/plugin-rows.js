// The connected apps, one short row each: on or off, how it is doing, and the one press that helps.
// The name opens the page of the app, which has everything else.
import { el, announce, formatDateTime } from "./dom.js";
import { icon } from "./components.js";
import { request } from "./api.js";
import { action, chip, failure, flash, head, loading, note, row, stack, sub } from "./studio.js";
import { saveWho, whoText } from "./app-who.js";
import { signInBox } from "./plugin-connect.js";
import { MY_CHROME } from "./plugin-my-chrome.js";
import { launcherIssue } from "./plugin-setup.js";
import { missingLauncher } from "./chat-plugins.js";
import { browserState } from "./plugin-browser.js";

const post = (id, part, body = {}) => request("/api/local/plugins/" + encodeURIComponent(id) + "/" + part, { method: "POST", body });
export const appHref = id => "#/plugins?app=" + encodeURIComponent(id);

// How one account is doing in plain words, and the one thing that helps.
export function accountState(plugin, account) {
  if (account.paused) return { text: "Off", tone: "" };
  if (plugin.preview) return { text: account.ready ? "Example" : "Offline example", tone: "" };
  const launcher = missingLauncher(plugin, account);
  if (launcher) return { text: launcherIssue(launcher), tone: "warn" };
  // Said before "Something is missing": an account without its browser is not ready either.
  const browser = browserState(plugin, account);
  if (browser?.issue) return { text: browser.label, tone: "warn" };
  if (account.key_state === "unknown") return { text: "Eva cannot open the key store. Unlock it, then test again.", tone: "warn", fix: "test" };
  if (account.signed_in && account.needs_key) return { text: "Its sign-in is missing", tone: "warn", fix: "sign" };
  if (account.needs_key || account.ready === false) return { text: "Something is missing, such as its key", tone: "warn", fix: "form" };
  if (!account.enabled_harnesses?.length) return plugin.id === MY_CHROME ? { text: "Not shared", tone: "" } : { text: "On for nobody", tone: "warn", fix: "everyone" };
  if (account.tested?.ok === false) {
    const { at, why, refused_key: refused } = account.tested;
    if (refused) return account.signed_in ? { text: "Its sign-in has ended", tone: "warn", fix: "sign" } : { text: "Key refused", tone: "warn", fix: "key", why };
    return { text: [why ? "Did not work" : "Did not answer", formatDateTime(at)].filter(Boolean).join(" · "), tone: "warn", fix: "test", why };
  }
  // Some services list their tools before anyone signed in, and a browser before a page is open.
  if (account.tested?.ok && plugin.setup?.auth === "server-login" && !account.signed_in) return { text: "Answers, sign-in not checked", tone: "" };
  if (account.tested?.ok && browser) return { text: "Answers, no page opened yet", tone: "" };
  if (account.tested?.ok) return { text: "Works", tone: "ok" };
  return { text: "Not tested yet", tone: "", fix: "test" };
}

export function usedBy(account, agents) {
  const enabled = agents.filter(a => a.enabled);
  return whoText(account.only_for, agents, account.enabled_harnesses?.length ? enabled.filter(a => a.policy_accounts?.includes(account.id)) : []);
}

/** What a person can do with an app. `below` shows the progress and what went wrong. */
export function appActions(plugin, account, { below, openForm, changed }) {
  const { id, label } = account;
  async function run(work, undo) {
    try { await work(); } catch (e) { undo?.(); below.replaceChildren(note(failure(e), "error")); }
  }
  function power() {
    const box = el("input", { type: "checkbox", checked: !account.paused, attrs: { role: "switch", "aria-label": label + " on" } });
    box.addEventListener("change", () => run(async () => {
      await post(id, "switch", { on: box.checked });
      announce(label + (box.checked ? " is on." : " is off."));
      changed();
    }, () => { box.checked = !box.checked; }));
    return el("label", { class: "your-plugin-switch" }, box);
  }
  const test = () => run(async () => {
    below.replaceChildren(loading("Asking " + label + " for its tools…"));
    const seen = await post(id, "check");
    below.replaceChildren();
    if (seen.ok) flash(label + " works.");
    else announce(seen.problem);
    changed();
  });
  const signIn = () => below.replaceChildren(signInBox({ account: id }, {
    done: () => { below.replaceChildren(); changed(); }, stopped: text => below.replaceChildren(text ? note(text, "error") : ""),
  }));
  const everyone = () => run(async () => {
    await saveWho(id, "everyone");
    announce(label + " is on for Eva’s agents.");
    changed();
  });
  function remove(then = changed) {
    const yes = action("Remove", () => run(async () => {
      await request("/api/local/plugins/accounts/" + encodeURIComponent(id), { method: "DELETE" });
      flash(label + " removed.");
      then();
    }), "danger");
    const saved = account.signed_in ? " Eva also deletes its sign-in." : account.key_state === "not_required" ? "" : " Eva also deletes its saved key.";
    below.replaceChildren(note("Remove " + label + "?" + saved + " No agent can use it then. You can connect it again later.", "warn"),
      row(yes, action("Keep it", () => below.replaceChildren(), "quiet")));
    yes.focus();
  }
  const form = () => openForm(plugin, account);
  const fixes = { form: ["Fix it", form], key: ["Change the key", form], sign: ["Sign in again", signIn], everyone: ["Turn on for all agents", everyone], test: ["Test", test] };
  // The person's own Chrome is checked and shared on its page.
  const fix = plugin.id !== MY_CHROME && fixes[accountState(plugin, account).fix];
  return { power, test, signIn, remove, fix: () => fix ? action(fix[0], fix[1], "primary") : null };
}

function accountRow(plugin, account, { agents, openForm, changed }) {
  const below = stack();
  const state = accountState(plugin, account), used = usedBy(account, agents);
  const does = appActions(plugin, account, { below, openForm, changed });
  return el("section", { class: "your-plugin", attrs: { "data-your-plugin": account.id } },
    el("div", { class: "your-plugin-line" }, does.power(),
      el("a", { class: "your-plugin-name", href: appHref(account.id) }, el("strong", { text: account.label }),
        sub([plugin.label !== account.label && plugin.label, used !== "Nobody" && used].filter(Boolean).join(" · ")),
        state.why && el("span", { class: "your-plugin-why", text: state.why })),
      chip(state.text, state.tone), does.fix(),
      el("a", { class: "your-plugin-open", href: appHref(account.id), tabindex: -1, attrs: { "aria-label": "Open " + account.label } }, icon("chevron"))),
    below);
}

export function yourPlugins(plugins, options) {
  const rows = plugins.flatMap(plugin => (plugin.accounts || []).map(account => ({ plugin, account: { ...account, label: account.label || plugin.label } })));
  if (!rows.length) return null;
  rows.sort((a, b) => a.account.label.localeCompare(b.account.label));
  return el("section", { class: "studio your-plugins", attrs: { "aria-label": "Your apps" } },
    head("Your apps", chip(String(rows.length))),
    ...rows.map(({ plugin, account }) => accountRow(plugin, account, options)));
}
