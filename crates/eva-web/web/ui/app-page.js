// The page of one connected app: its name, how it is doing, on or off, who may use it, and what it may do alone.
// Everything else is in the menu with the three dots.
import { announce, clear, el, formatDateTime } from "./dom.js";
import { commandBox, icon } from "./components.js";
import { request } from "./api.js";
import { menuFor, moreButton } from "./menu.js";
import { action, failure, link, loading, note, row, sheet, stack, sub } from "./studio.js";
import { appRules, slackAccess, letItLook, readRules, saveProgram, toolCount } from "./app-rules.js";
import { chooseWho } from "./app-who.js";
import { accountState, appActions, usedBy } from "./plugin-rows.js";
import { MY_CHROME } from "./plugin-my-chrome.js";

// The page is drawn again with every change around it. What a person opened here stays.
let kept = null;
menuFor("[data-app-page]", node => kept?.id === node.dataset.appPage ? kept.menu() : null);

/** `options.part` adds what belongs to some apps only, such as the form for the key. */
export function appPage(plugin, account, options) {
  if (kept?.id !== account.id) kept = onePage(account.id);
  kept.show(plugin, account, options);
  return kept.node;
}
export const leaveAppPage = () => { kept = null; };

/** For an address of an app that was removed. */
export const noSuchApp = () => el("section", { class: "studio app-page" }, back(), note("This app is not connected any more."));
const back = () => el("a", { class: "app-back", href: "#/plugins" }, icon("chevron"), "Plugins");

function onePage(id) {
  const node = el("section", { class: "studio app-page", attrs: { "data-app-page": id } });
  const top = el("div", { class: "app-top" }), below = stack(), part = el("div"), may = stack(loading("Reading what it may do…"));
  node.append(back(), top, below, part, may);
  let plugin, account, options, does, rules = null, drawn = "";

  async function read() {
    if (plugin.transport === "none") return may.replaceChildren(sub("Eva uses this connection itself. It has no tools for agents."));
    try { showRules(await readRules(id)); } catch (e) {
      if (!rules) may.replaceChildren(note(failure(e), "error"), row(action("Try again", read)));
    }
  }
  function showRules(report) {
    if (rules) rules.show(report);
    else rules = appRules(report, { changed: () => { drawMay(); options.changed(); } });
    drawMay();
  }

  const press = (label, work, kind) => {
    const button = action(label, async () => {
      button.disabled = true;
      try { await work(); below.replaceChildren(); } catch (e) { below.replaceChildren(note(failure(e), "error")); }
      button.disabled = false;
    }, kind);
    return button;
  };

  function drawMay() {
    const report = rules.now();
    if (report.fixed) return may.replaceChildren();
    if (!report.listed && !toolCount(report)) return may.replaceChildren(note("Eva has not seen its tools yet. Test it once to list them."));
    const look = letItLook(report), active = document.activeElement;
    may.replaceChildren(
      el("h2", { text: "What it may do" }),
      plugin.id !== "slack" && report.looks_only ? el("div", { class: "app-line" }, el("span", { text: "Connected for looking only." }), press("Let it make changes", changes)) : "",
      rules.node, look ? row(press(look, () => rules.letLook(), "primary")) : "",
      sub("Ask follows the mode of the chat or session. A routine leaves out what asks."));
    // The rows were put in again, which takes the focus away.
    if (rules.node.contains(active)) active.focus({ preventScroll: true });
  }
  async function changes() {
    await request("/api/local/plugins/accounts/" + encodeURIComponent(id), { method: "PUT", body: { read_only: false } });
    announce(account.label + " can make changes now. It asks before each one.");
    await options.changed();
    does.test();
  }

  function stateLine() {
    const state = accountState(plugin, account), at = account.tested?.ok && state.tone === "ok" && formatDateTime(account.tested.at);
    return el("p", { class: "app-state " + state.tone }, el("span", { class: "app-dot" }),
      [plugin.label !== account.label && plugin.label, at ? "Works, checked " + at.charAt(0).toLowerCase() + at.slice(1) : state.text].filter(Boolean).join(" · "),
      state.why && el("span", { class: "your-plugin-why", text: state.why }));
  }

  function drawTop() {
    const used = usedBy(account, options.agents), mine = plugin.id === MY_CHROME;
    const fix = does.fix();
    top.replaceChildren(
      el("header", { class: "app-head" }, el("span", { class: "app-letter", text: account.label.charAt(0).toUpperCase(), attrs: { "aria-hidden": "true" } }),
        el("div", { class: "app-name" }, el("h1", { class: "title", text: account.label, tabindex: -1 }), stateLine()),
        does.power(), mine ? null : moreButton("More for " + account.label)),
      fix ? row(fix) : "",
      plugin.id === "slack" ? el("div", { class: "app-line" },
        el("span", { text: account.read_only ? "Read only" : "Write tools enabled" }),
        press("Slack access", () => slackAccess(account, account.read_only, options.changed))) : "",
      mine ? "" : el("button", { type: "button", class: "app-who", on: { click: who } },
        el("span", { text: "Who may use it" }), el("span", { class: "app-who-now", text: used }), icon("chevron")));
  }
  const who = () => chooseWho(account, options.changed).catch(e => below.replaceChildren(note(failure(e), "error")));

  function programs() {
    const ui = sheet("Other programs", { center: true }), status = stack();
    const one = (label, on, save) => {
      const box = el("input", { type: "checkbox", checked: on, attrs: { role: "switch" } });
      box.addEventListener("change", async () => {
        status.replaceChildren();
        try { await save(box.checked); announce("Saved."); await options.changed(); }
        catch (e) { box.checked = !box.checked; status.replaceChildren(note(failure(e), "error")); }
      });
      return el("label", { class: "app-program" }, el("span", { text: label }), el("span", { class: "your-plugin-switch" }, box));
    };
    const direct = (key, label) => one(label, account.enabled_harnesses.includes(key), on => request("/api/local/plugins/accounts/" + encodeURIComponent(id), { method: "PUT",
      body: { enabled_harnesses: on ? [...account.enabled_harnesses, key] : account.enabled_harnesses.filter(h => h !== key) } }));
    const limits = plugin.read_only_enforced && !account.signed_in;
    ui.body.append(
      sub("In a chat that one of these programs answers, it can use the tools that are on Allow."),
      ...rules.now().programs.map(p => one(p.label, p.on, async on => showRules(await saveProgram(id, p.id, on)))),
      el("h3", { text: "Without Eva in between" }),
      sub("These start the app themselves, so Eva cannot ask there. " + (limits ? "They only look, until all three rows are on Allow." : "They get all of its tools.")),
      direct("freehand", "FreeHand"), direct("claude", "Claude Code, in connected projects"),
      direct("codex", "Codex, in connected projects"), direct("omp", "OMP, in connected projects"), status);
    ui.foot.append(action("Done", ui.close, "primary"));
  }

  function commands() {
    const ui = sheet("In the terminal", { center: true });
    const name = /^[\w.-]+$/.test(account.label) ? account.label : id;
    ui.body.append(sub("Show what it may do:"), commandBox("eva plugins tools " + name),
      sub("Change a row or one tool:"), commandBox("eva plugins ask " + name + " changes"),
      sub("Test it:"), commandBox("eva plugins test " + name));
    ui.foot.append(link("Open the terminal", "#/terminal"), action("Done", ui.close, "primary"));
  }

  function menu() {
    if (!plugin || plugin.id === MY_CHROME) return null;
    const editable = !account.signed_in && plugin.fields?.length > 0;
    return { name: account.label, items: [
      { label: "Test", mark: "refresh", run: does.test },
      account.signed_in ? { label: "Sign in again", mark: "connections", run: does.signIn }
        : editable && { label: "Change key or settings", mark: "settings", run: () => options.openForm(plugin, account) },
      options.another && { label: "Connect another account", mark: "plus", run: () => options.another(plugin) },
      "-",
      options.projects && { label: "Projects", mark: "folder", run: () => options.projects(account, plugin) },
      rules && { label: "Other programs", mark: "packs", run: programs },
      { label: "In the terminal", mark: "terminal", run: commands },
      ...(options.more?.(plugin, account) || []),
      "-",
      { label: "Remove", danger: true, run: () => does.remove(() => { location.hash = "#/plugins"; options.changed(); }) },
    ] };
  }

  return {
    id, node, menu,
    show(nextPlugin, nextAccount, next) {
      [plugin, account, options] = [nextPlugin, { ...nextAccount, label: nextAccount.label || nextPlugin.label }, next];
      const now = JSON.stringify([account, options.agents, plugin.label, plugin.setup]);
      if (now !== drawn) {
        drawn = now;
        does = appActions(plugin, account, { below, openForm: options.openForm, changed: options.changed });
        drawTop();
        void read();
      }
      clear(part);
      for (const extra of options.part(plugin, account)) if (extra) part.append(extra);
    },
  };
}
