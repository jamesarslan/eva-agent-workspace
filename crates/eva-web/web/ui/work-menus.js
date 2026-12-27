// What the menu offers on a Work session and on a project in Work.
import { fetchWorkSessionHistory } from "./api.js";
import { addressItems, projectItems, referItems, saveChat } from "./chat-menus.js";
import { menuFor, moreButton } from "./menu.js";
import { refreshMine } from "./other-evas.js";
import { archiveSession, deleteSession, renameSession } from "./work-session.js";

const PAGES = 100; // With 200 events each, far more than a session has.

/** What was said in a session, in the shape of the messages of a chat. */
async function said(id) {
  const events = [];
  for (let page = 0, before = Number.MAX_SAFE_INTEGER; page < PAGES; page++) {
    const older = await fetchWorkSessionHistory(id, { before, limit: 200 });
    if (!older.events?.length) break;
    events.unshift(...older.events);
    if (!older.has_more_before) break;
    before = older.events[0].seq;
  }
  return events.filter(ev => ev.kind === "user_message" || ev.kind === "assistant_text").map(ev => ({
    sender: ev.kind === "user_message" ? "user" : "agent", created_at: ev.created_at,
    content: String(ev.payload?.message || ev.payload?.text || ""),
  }));
}

export const sessionMenuButton = title => moreButton("Options for " + title, "work-session-more");

function sessionMenu(session, { title, open, agent, saved, gone, preview }) {
  const { id } = session, href = "#/work/s/" + encodeURIComponent(id);
  return { name: "Options for " + title, items: [
    !open && { label: "Open", mark: "forward", run: () => { location.hash = href; } },
    !open && preview && { label: "Preview", mark: "inspect", run: preview },
    ...referItems({ kind: "session", id, title }, false),
    "-",
    { label: "Rename…", run: () => renameSession(session, title, saved) },
    ...addressItems(href, id),
    { label: "Export as Markdown", mark: "library", run: () => saveChat({ title, id, agent, read: () => said(id) }) },
    "-",
    { label: session.archived ? "Put back" : "Archive", disabled: session.live,
      hint: session.live ? "End or stop the session first." : "", run: () => archiveSession(session, !session.archived, gone) },
    { label: "Delete…", danger: true, disabled: session.live, hint: session.live ? "End or stop the session first." : "",
      run: () => deleteSession(session, title, gone) },
  ] };
}

/**
 * `host` is what the page can do: session(id), title(session), agent(session), preview(id) or
 * nothing when the page has no preview, saved(session), gone(session), project(id),
 * projectOptions(project).
 */
export function wireWorkMenus(host) {
  menuFor(".work-session-line, .work-session-title-line", node => {
    const open = node.matches(".work-session-title-line");
    const session = host.session(open ? "" : node.querySelector("[data-session-id]")?.dataset.sessionId);
    return session ? sessionMenu(session, { title: host.title(session), open, agent: host.agent(session), saved: host.saved,
      gone: () => host.gone(session), preview: () => host.preview(session.id) }) : null;
  });
  // The same in the list of the side bar, on every page.
  menuFor("[data-list-session]", node => {
    const { listSession: id, title, liveSession } = node.dataset, open = location.hash === "#/work/s/" + encodeURIComponent(id);
    return sessionMenu({ id, live: liveSession !== undefined }, { title, open, agent: "Eva", saved: saved => {
      if (open) host.saved(saved);
      refreshMine();
    }, gone: () => {
      if (open) location.hash = "#/";
      refreshMine();
    } });
  });
  menuFor(".work-project-row[data-project-id]", node => {
    const project = host.project(node.dataset.projectId);
    return project ? { name: "Options for " + project.name, items: projectItems(project, () => host.projectOptions(project)) } : null;
  });
}
