// Connect the owner's saved computers with each other over SSH: look first, then add the missing
// keys once the owner says yes to that exact plan.
import { el } from "./dom.js";
import { commandBox } from "./components.js";
import { currentSessionRevision } from "./api.js";
import { action, failure, loading, note, sheet, sub } from "./studio.js";
import { computers } from "./add-computer.js";

const direction = link => link.from + (link.way === "cannot" ? " cannot sign in to " : " can sign in to ") + link.to;

function obstacle(titles, why, line, hint = "") {
  return el("li", { class: "together-problem" },
    ...titles.map(title => el("strong", { text: title })),
    why ? sub(why) : null,
    line ? commandBox(line, hint ? { hint } : {}) : null);
}

function problems(plan, includeMissing = false) {
  const hosts = (plan.computers || []).filter(c => c.why || c.command);
  const said = new Set(hosts.map(c => c.why).filter(Boolean));
  const groups = new Map();
  for (const link of plan.links || []) {
    if (includeMissing ? link.way === "works" : link.way !== "cannot") continue;
    if (link.why && said.has(link.why)) continue;
    const key = link.why || link.line ? JSON.stringify([link.why || "", link.line || ""]) : Symbol();
    let group = groups.get(key);
    if (!group) groups.set(key, group = { titles: [], why: link.why, line: link.line });
    group.titles.push(direction(link));
  }
  const items = [
    ...hosts.map(c => obstacle([c.name], c.why, c.command, "On this computer, in a terminal")),
    ...[...groups.values()].map(g => obstacle(g.titles, g.why, g.line)),
  ];
  return items.length ? el("ul", { class: "together-problems" }, items) : null;
}

/** Open the sheet that connects the owner's saved computers with each other. */
export function connectComputers(onChanged = () => {}) {
  const revision = currentSessionRevision();
  let changed = false;
  const ui = sheet("Connect your computers", { center: true, onClose: () => { if (changed) onChanged(); } });
  const open = () => ui.dialog.open && revision === currentSessionRevision();
  const close = (kind = "quiet") => action("Close", ui.close, kind);

  function show(nodes, ...feet) {
    if (!open()) return;
    ui.body.replaceChildren(...nodes.filter(Boolean));
    ui.foot.replaceChildren(...feet.filter(Boolean));
  }

  async function look(banner = "") {
    show([banner && note(banner, "warn"), loading("Looking which of your computers can sign in to each other…")], close());
    try {
      const plan = await computers("together", {});
      if (!open()) return;
      const missing = (plan.links || []).filter(l => l.way === "missing");
      const cannot = problems(plan);
      if (!missing.length) {
        return show([
          banner && note(banner, "warn"),
          cannot ? note("Nothing Eva can connect on her own. Do what stands here, then connect them again.", "warn") : note("All your computers can sign in to each other already.", "ok"),
          cannot,
        ], close("primary"));
      }
      show([
        banner && note(banner, "warn"),
        el("p", { text: "New after your yes:" }),
        el("ul", { class: "together-list" }, missing.map(l => el("li", { text: direction(l) }))),
        cannot ? el("section", { class: "together-section" }, el("h3", { text: "Cannot be connected" }), cannot) : null,
        el("p", { class: "studio-sub", text: plan.means }),
      ], close(), action("Connect them", () => void connect(plan.stamp), "primary"));
    } catch (error) {
      show([note(failure(error), "error")], close(), action("Try again", () => void look(), "primary"));
    }
  }

  async function connect(stamp) {
    show([loading("Connecting…")]);
    try {
      const done = await computers("together", { stamp });
      changed = true;
      if (!open()) {
        if (revision === currentSessionRevision()) onChanged();
        return;
      }
      const left = problems(done, true);
      show(left ? [note("Some directions are left. Do what stands here, then connect them again.", "warn"), left]
        : [note("Done. All your computers can sign in to each other.", "ok")], close("primary"));
    } catch (error) {
      if (error?.status === 409 && error?.code === "changed") {
        void look(failure(error));
        return;
      }
      show([note(failure(error), "error")], close(), action("Try again", () => void look(), "primary"));
    }
  }

  void look();
}
