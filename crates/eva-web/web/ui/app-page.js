// The page of one connected app: its name, how it is doing, on or off, who may use it, and what it may do alone.
// Everything else is in the menu with the three dots.
import { announce, clear, el, formatDateTime } from "./dom.js";
import { commandBox, icon } from "./components.js";
import { currentSessionRevision, request } from "./api.js";
import { menuFor, moreButton } from "./menu.js";
import { action, failure, link, loading, note, row, sheet, stack, sub } from "./studio.js";
import { appRules, slackAccess, letItLook, readRules, saveProgram, toolCount } from "./app-rules.js";
import { chooseWho } from "./app-who.js";
import { accountState, appActions, appMark, usedBy } from "./plugin-rows.js";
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
const back = () => el("a", { class: "app-back", href: "#/plugins" }, icon("chevron"), "Connectors");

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
      row(action("Other programs", programs, "quiet"),
        options.projects && action("Projects", () => options.projects(account, plugin), "quiet")),
      el("h2", { text: "What it may do" }),
      plugin.id !== "slack" && report.looks_only ? el("div", { class: "app-line" }, el("span", { text: "Connected for looking only." }), press("Let it make changes", changes)) : "",
      rules.node, look ? row(press(look, () => rules.letLook(), "primary")) : "",
      sub("Ask follows the mode of the chat or session. A routine leaves out what asks."));
    // The rows were put in again, which takes the focus away.
    if (rules.node.contains(active)) active.focus({ preventScroll: true });
  }
  async function changes() {
    await request("/api/local/plugins/accounts/" + encodeURIComponent(id), { method: "PUT", body: { read_only: false } });
    announce(account.label + " can make changes now. Its tool permissions still apply.");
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
      el("header", { class: "app-head" }, appMark(plugin),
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
    const revision = currentSessionRevision();
    const active = () => ui.body.isConnected && revision === currentSessionRevision();
    const change = body => request("/api/local/plugins/" + encodeURIComponent(id) + "/sharing", { method:"POST", body });
    let saving = false;
    const one = (key, label, on, save, locked = false) => {
      const box = el("input", { type: "checkbox", checked: on, disabled: locked && !on,
        attrs: { role: "switch", "data-share": key } });
      box.addEventListener("change", async () => {
        if (saving || !active()) { box.checked = on; return; }
        saving = ui.body.inert = true;
        status.replaceChildren();
        try {
          const next = await save(box.checked);
          if (revision !== currentSessionRevision()) return;
          showRules(next);
          if (active()) draw(next);
          announce("Saved.");
          void options.changed();
        } catch (e) {
          box.checked = on;
          status.replaceChildren(note(failure(e), "error"));
        } finally {
          saving = ui.body.inert = false;
          if (active()) ui.body.querySelector('[data-share="' + CSS.escape(key) + '"]')?.focus({ preventScroll:true });
        }
      });
      return el("label", { class: "app-program" }, el("span", { text: label }), el("span", { class: "your-plugin-switch" }, box));
    };
    function draw(report) {
      const sharing = report.sharing;
      const direct = (program, label) => one("direct-" + program, label,
        sharing?.direct?.[program] === true || (program === "freehand" && sharing?.freehand_chat_only === true),
        on => change({ scope:"direct", program, on }), !sharing?.unrestricted);
      ui.body.replaceChildren(
        el("strong", { text:report.label }),
        sub("In chats these programs can use the shared tools set to Allow."),
        ...report.programs.map(p => one("chat-" + p.id, p.label, p.on, on => saveProgram(id, p.id, on))));
      if (sharing) {
        const reason = !sharing.unrestricted ? "Only active connections available to all agents can be shared outside a chat."
          : sharing.projects ? "Limited to connected projects. Turn on both OMP switches for discovery there."
          : !sharing.omp_tools ? "Turn on OMP above and allow at least one compatible tool."
          : "Share " + sharing.omp_tools + (sharing.omp_tools === 1 ? " tool" : " tools") + " with OMP in any trusted folder on this computer. Connecting a project ends this access.";
        ui.body.append(el("h3", { text:"OMP in Workbench" }), sub(reason),
          one("omp-folders", "All trusted folders", sharing.omp_all_folders, on => change({ scope:"omp_folders", on }),
            !sharing.unrestricted || sharing.projects > 0 || !sharing.omp_tools));
      }
      ui.body.append(el("h3", { text: "Direct connections" }),
        sub("These programs can start the app themselves, so Eva cannot ask there. They may have access to more tools than in Chat."));
      if (sharing) ui.body.append(direct("freehand", "FreeHand"), direct("claude", "Claude Code, in connected projects"),
        direct("codex", "Codex, in connected projects"), direct("omp", "OMP, in connected projects"),
        direct("pi", "Pi, in connected projects"));
      else ui.body.append(sub("Update Eva on this computer to change project access here."));
      ui.body.append(status);
    }
    draw(rules.now());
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
