// The connected apps, one short row each: on or off, how it is doing, and the one press that helps.
// The name opens the page of the app, which has everything else.
import { el, announce, formatDateTime } from "./dom.js";
import { icon } from "./components.js";
import { request } from "./api.js";
import { action, chip, failure, flash, head, loading, note, row, stack, sub, svgNode } from "./studio.js";
import { saveWho, whoText } from "./app-who.js";
import { signInBox } from "./plugin-connect.js";
import { MY_CHROME } from "./plugin-my-chrome.js";
import { launcherIssue } from "./plugin-setup.js";
import { missingLauncher } from "./chat-plugins.js";
import { browserState } from "./plugin-browser.js";

const post = (id, part, body = {}) => request("/api/local/plugins/" + encodeURIComponent(id) + "/" + part, { method: "POST", body });
export const appHref = id => "#/plugins?app=" + encodeURIComponent(id);

// Self-contained marks keep the directory usable offline and avoid loading
// third-party images as someone browses accounts.
export function appMark(plugin) {
  const id = (plugin.id || "").replace(/-imap-read$|-read$|-cli$/, "");
  const path = (d, fill) => svgNode("path", { d, fill });
  const marks = {
    gmail: () => [path("M2 6v14h4V9l-4-3","#4285f4"), path("M22 6v14h-4V9l4-3","#34a853"),
      path("M2 5q0-2 2-1l8 6 8-6q2-1 2 1v4l-10 7L2 9Z","#ea4335"),path("M18 5.5 20 4q2-1 2 1v4l-4 3Z","#fbbc04")],
    icloud: () => [path("M6 19a5 5 0 0 1-1-10 7 7 0 0 1 13.6 1A4.55 4.55 0 1 1 19 19Z","#319afa")],
    outlook: () => [path("M8 3h12v17H8Z","#0876d1"),path("M8 9h15v12H8Z","#219aec"),
      path("M8 9h15l-7 6Z","#b6e2fc"),path("M1 6h13v13H1Z","#084fa5"),
      svgNode("ellipse",{cx:7.5,cy:12.5,rx:2.6,ry:3.3,fill:"none",stroke:"white","stroke-width":1.7})],
    slack: () => ["#36c5f0","#2eb67d","#ecb22e","#e01e5a"].map((fill,n) =>
      svgNode("g",{transform:"rotate(" + n*90 + " 12 12)"},
        svgNode("rect",{x:1,y:7,width:10,height:4,rx:2,fill}),path("M11 5H9a2 2 0 1 1 2-2Z",fill))),
    "google-workspace": () => [path("M9 2h6L5 20l-4-6Z","#34a853"),path("M9 2h6l8 13h-7Z","#fbbc04"),path("M5 20l3-6h15l-4 6Z","#4285f4")],
    "microsoft-365": () => ["#f25022","#7fba00","#00a4ef","#ffb900"].map((fill,n) =>
      svgNode("rect",{x:2+(n%2)*11,y:2+Math.floor(n/2)*11,width:9,height:9,fill})),
    linear: () => [svgNode("circle", { cx:12, cy:12, r:10, fill:"#585ad5" }),
      path("M2 5l17 17h-2L2 7ZM2 10l12 12h-2L2 12ZM2 15l7 7H7L2 17Z","white")],
    notion: () => [path("M3 3h18v18H3Z","#171717"),path("M6 6h3l7 9V6h2v12h-3l-7-9v9H6Z","white")],
    github: () => [path("M12 1a11 11 0 0 0-3.5 21.4v-3c-3 .7-3.8-1-4-1.6-.3-.8-.9-1.2-1.3-1.6 1-.7 1.8.2 2.3.8 1 1.5 2.2 1 3 .6 0-.8.4-1.4.8-1.7-3.4-.5-5.3-2.2-5.3-5.6 0-1.2.4-2.3 1.3-3.2-.3-1-.3-2 .2-3 1.3 0 2.6.7 3.5 1.4a12 12 0 0 1 6 0A7 7 0 0 1 18.5 4c.5 1 .5 2 .2 3a5 5 0 0 1 1.3 3.2c0 3.4-1.9 5.1-5.3 5.6.5.5.8 1.2.8 2v4.6A11 11 0 0 0 12 1Z","#20232a")],
  };
  const make = Object.hasOwn(marks,id) && marks[id];
  const symbol = { chat:"chat", mail:"notice-draft", work:"library", code:"work", browser:"computer", search:"search",
    data:"models", automation:"routines", "3d":"packs", docs:"notice-page", cloud:"machines", voice:"mic" };
  const color = String(plugin.category || "").toLowerCase();
  return el("span", {class:"app-mark" + (make ? " branded" : ""), attrs:{"aria-hidden":"true","data-kind":color}},
    make ? svgNode("svg", {viewBox:"0 0 24 24"}, ...make()) : icon(Object.hasOwn(symbol, color) ? symbol[color] : "plugins"));
}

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
  if (!account.enabled_harnesses?.length && !sharedPrograms(account).length) {
    // Opting out of a reader's narrow grant must not suggest sharing it with everyone.
    if ([MY_CHROME, "slack", "imap"].includes(plugin.id) || plugin.id?.endsWith("-read")) {
      return { text: "Not shared", tone: "" };
    }
    return { text: "On for nobody", tone: "warn", fix: "everyone" };
  }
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

const sharedPrograms = account => ["OMP", "Pi", "Codex", "Claude"].filter(
  name => account[name.toLowerCase() + "_chat_tools"]?.length);

export function usedBy(account, agents) {
  if (!account.enabled_harnesses?.length) {
    const shared = sharedPrograms(account);
    if (!shared.length) return "Nobody";
    if (!account.only_for) return shared.join(", ");
  }
  return whoText(account.only_for, agents, agents.filter(a => a.enabled && a.policy_accounts?.includes(account.id)));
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
    const previous = document.activeElement;
    const yes = action("Remove", () => run(async () => {
      if (yes.disabled) return;
      yes.disabled = keep.disabled = true;
      await request("/api/local/plugins/accounts/" + encodeURIComponent(id), { method: "DELETE" });
      flash(label + " removed.");
      then();
    }), "danger");
    const keep = action("Keep it", () => { below.replaceChildren(); previous?.focus(); }, "quiet");
    const saved = account.signed_in ? " Eva also deletes its sign-in." : account.key_state === "not_required" ? "" : " Eva also deletes its saved key.";
    below.replaceChildren(note("Remove " + label + "?" + saved + " No agent can use it then. You can connect it again later.", "warn"),
      row(yes, keep));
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
    el("div", { class: "your-plugin-line" }, appMark(plugin),
      el("a", { class: "your-plugin-name", href: appHref(account.id) }, el("strong", { text: account.label }),
        sub([plugin.label !== account.label && plugin.label,
          account.read_only && "Read only", used !== "Nobody" && used].filter(Boolean).join(" · ")),
        state.why && el("span", { class: "your-plugin-why", text: state.why })),
      chip(state.text, state.tone), does.power(), does.fix(),
      el("a", { class:"studio-action", href:appHref(account.id), text:"Manage", attrs:{"aria-label":"Manage " + account.label} }),
      plugin.id !== MY_CHROME && action("Remove", () => does.remove(), "quiet remove-app")),
    below);
}

export function yourPlugins(plugins, options) {
  const rows = plugins.flatMap(plugin => (plugin.accounts || []).map(account => ({ plugin, account: { ...account, label: account.label || plugin.label } })));
  if (!rows.length) return null;
  rows.sort((a, b) => a.account.label.localeCompare(b.account.label));
  const compact = options.showAll && rows.length > 3;
  const more = compact ? action("See all " + rows.length, options.showAll, "quiet") :
    rows.length > 1 ? chip(String(rows.length)) : null;
  return el("section", { class: "studio your-plugins", attrs: { "aria-label": "Your apps" } },
    head(rows.length === 1 ? "Saved account" : "Saved accounts", more),
    ...(compact ? rows.slice(0, 3) : rows).map(({ plugin, account }) => accountRow(plugin, account, options)));
}
