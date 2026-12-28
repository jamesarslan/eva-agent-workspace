// The line "Apps" beside a Work session of Eva Native: what its agent can use from the next message on, why another
// connected app is not there, and the button that adds one.
import { announce, el } from "./dom.js";
import { request } from "./api.js";
import { slackAccess } from "./app-rules.js";
import { chooseWho } from "./app-who.js";
import { appsChanged, connectSheet } from "./plugin-connect.js";
import { action, failure, link, loading, note } from "./studio.js";

// The page draws the details again with every step of the agent. The open session keeps its line.
let now = null;
window.addEventListener("eva:apps-changed", () => now?.read());

const hasApps = (session) => session?.harness === "eva" && session.native_tools && (session.live || session.resumable);

const add = (agent) => connectSheet({
  chat: { agent: agent.id, name: agent.name }, changed: appsChanged, openOwnForm: () => { location.hash = "#/plugins"; },
});
const change = async (app, part, body, said) => {
  await request("/api/local/plugins/" + encodeURIComponent(app.id) + "/" + part, { method: "POST", body });
  announce(said);
  appsChanged();
};
// What makes an app usable here: { label, run }.
const fixesFor = (agent) => ({
  allow: (app) => ({ label: "Allow for " + agent.name, run: () => change(app, "give", { agent: agent.id }, agent.name + " can use " + app.label + " from the next message.") }),
  turn_on: (app) => ({ label: "Turn on", run: () => change(app, "switch", { on: true }, app.label + " is on.") }),
  who: (app) => ({ label: "Choose who", run: () => chooseWho(app, appsChanged) }),
  open: () => ({ label: "Open Plugins", href: "#/plugins" }),
});

// The same for the list behind "+": which apps this session can use, and one press for the others.
let listed = null;
window.addEventListener("eva:apps-changed", () => { listed = null; });
// Two accounts of one app are one app to a person.
const hasSlackAccess = app => app.usable && typeof app.slack_read_only === "boolean";
const openSlack = app => slackAccess(app, app.slack_read_only, appsChanged);
const usableApps = apps => [...new Set(apps.filter(app => app.usable).map(app => app.label))];

export function appEntries(session) {
  if (!hasApps(session)) return null;
  const { id } = session;
  const found = () => (listed?.id === id ? listed.found : null);
  const usable = () => usableApps(found()?.apps || []);
  return {
    note: () => usable().slice(0, 2).join(", ") + (usable().length > 2 ? " +" + (usable().length - 2) : ""),
    load: async () => {
      const { apps } = await request("/api/local/work-sessions/" + encodeURIComponent(id) + "/apps");
      listed = { id, found: apps || { apps: [] } };
    },
    entries: () => {
      if (!found()) return null;
      const { agent, apps, can_add: open } = found();
      return [
        ...apps.map((app) => {
          if (hasSlackAccess(app)) return { id: "app-" + app.id, text: app.label,
            line: app.slack_read_only ? "Slack · Read only" : "Slack · Write tools enabled", note: "Slack access", pick: () => openSlack(app) };
          const fix = !app.usable && fixesFor(agent)[app.fix]?.(app);
          return { id: "app-" + app.id, text: app.label, line: app.usable ? "" : app.why, note: app.usable ? "On" : fix?.label || "", href: fix?.href, stay: app.usable,
            pick: app.usable ? () => {} : fix?.run && (() => fix.run().catch((error) => announce(failure(error)))) };
        }),
        "-", open && { id: "add-app", icon: "plus", text: "Add an app…", pick: () => add(agent) },
      ];
    },
  };
}

/** `null` for a session that cannot use Eva's apps, such as one of another program. */
export function sessionApps(session) {
  if (!hasApps(session)) return null;
  if (now?.id !== session.id) now = line(session.id);
  // Another page or a card in the session may have changed something while the agent worked.
  if (now.status !== session.status && (!now.status || session.status === "idle")) void now.read();
  now.status = session.status;
  return now.node;
}

function line(id) {
  const node = el("div", { class: "session-apps", attrs: { "data-session-apps": id } }, loading("Reading…"));
  const mine = { id, node, status: "", read };
  let turn = 0;
  async function read() {
    const asked = ++turn;
    try {
      const { apps } = await request("/api/local/work-sessions/" + encodeURIComponent(id) + "/apps");
      if (asked === turn) show(apps);
    } catch (e) {
      if (asked === turn) node.replaceChildren(note(failure(e), "error"), action("Try again", read, "quiet"));
    }
  }

  // One press, then the line reads again what is true.
  const press = (label, work) => {
    const button = action(label, async () => {
      button.disabled = true;
      button.parentElement.querySelector(".studio-note")?.remove();
      try { await work(); } catch (e) { button.after(note(failure(e), "error")); }
      button.disabled = false;
    });
    return button;
  };
  function show(found) {
    if (!found) return node.replaceChildren("None");
    const { agent, apps, can_add: open } = found;
    const fixes = fixesFor(agent);
    const fixButton = app => {
      const fix = fixes[app.fix]?.(app);
      return fix?.href ? link(fix.label, fix.href) : fix && press(fix.label, fix.run);
    };
    const usable = usableApps(apps.filter(app => !hasSlackAccess(app)));
    node.replaceChildren(
      el("span", { attrs: { "data-apps-now": "" }, text: usable.join(", ") || (apps.some(hasSlackAccess) ? "" : found.reads_only ? "None. This agent only reads here." : "None yet") }),
      ...apps.filter(hasSlackAccess).map(app => el("div", { class: "session-app-off" },
        el("span", { text: app.label + (app.slack_read_only ? " · Read only" : " · Write tools enabled") }),
        action("Slack access", () => openSlack(app)))),
      ...apps.filter(app => !app.usable).map(app => el("div", { class: "session-app-off", attrs: { "data-app-off": app.id } },
        el("span", { text: app.label + ": " + app.why.charAt(0).toLowerCase() + app.why.slice(1) + "." }), fixButton(app))),
      open ? action("Add an app", () => add(agent), "", "plus") : "");
  }
  return mine;
}
