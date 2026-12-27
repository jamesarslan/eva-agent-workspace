// The names of project files in an answer, as buttons that open them in the Files list beside it.
// Only a file that is there and that the list can show becomes a button.
import { el } from "./dom.js";
import { send } from "./studio.js";

const SHOWN = /\.(png|jpe?g|webp|svg|md|markdown|txt|csv|tsv|json|html?|xml|css|[cm]?[jt]sx?|py|rs|go|java|kt|swift|c|h|cpp|rb|php|sh|sql|toml|ya?ml|log)$/i;
const MOST_FOLDERS = 6;

// "./out/chart.png" or the whole path inside `root`, as its parts. Hidden places stay out.
function partsOf(text, root) {
  let path = text.trim().replaceAll("\\", "/");
  if (root && path.startsWith(root + "/")) path = path.slice(root.length + 1);
  const parts = path.replace(/^\.\//, "").split("/");
  return SHOWN.test(path) && parts.every((part) => part && !part.startsWith(".") && !/[:*?"<>|\n]/.test(part)) ? parts : null;
}

/** `where()` gives { project, session, root }, or nothing when the folder cannot be shown. */
export function fileLinks({ where, open }) {
  let folders = new Map();
  // Whether it is there. A folder is asked only when the one above it names it.
  async function isThere(from, parts, folder = false) {
    const above = parts.slice(0, -1), key = above.join("/");
    if (above.length && !await isThere(from, above, true)) return false;
    if (!folders.has(key)) {
      if (folders.size >= MOST_FOLDERS) return false;
      folders.set(key, send("/api/agents/project-files", { project: from.project, session: from.session, path: above, filter: "" })
        .then((data) => data.entries, () => []));
    }
    return (await folders.get(key)).some((entry) => entry.name === parts.at(-1) && Boolean(entry.folder) === folder);
  }
  return {
    /** Look through one finished answer. */
    async mark(answer) {
      const from = where();
      if (!from || answer.dataset.links) return;
      answer.dataset.links = "1";
      for (const code of answer.querySelectorAll("code")) {
        const parts = !code.closest("pre, a, button") && partsOf(code.textContent, from.root);
        if (!parts || !await isThere(from, parts)) continue;
        const button = el("button", { type: "button", class: "file-link", title: "Open in Files", on: { click: () => open(parts) } });
        code.replaceWith(button);
        button.append(code);
      }
    },
    /** The folder changed, so the next answer is checked against a new look at it. */
    changed: () => { folders = new Map(); },
  };
}
