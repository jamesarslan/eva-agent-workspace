// The list that opens on "/" in the message box. Every command here is handled by this page and
// never sent to a model.

import { el } from "./dom.js";

const COMMANDS = [
  ["/new", "Start a new chat"],
  ["/model", "Choose the model for this chat"],
  ["/help", "Show all commands"],
  ["/template", "Insert a ready-made prompt"],
  ["/settings", "Change how Eva looks and starts"],
  ["/team", "Plan work for several agents", true],
  ["/remote", "Work with sessions on another computer", true],
  ["/desktop", "Let Eva use an app on this computer", true],
  ["/today", "Open Today"],
  ["/watch-factory", "Watch agents work"],
];

/** The page's own command in a message, or "". The others are read by their own features. */
export function pageCommand(text) {
  const command = String(text || "").trim().toLowerCase();
  return ["/new", "/model", "/help"].includes(command) ? command : "";
}

/**
 * Show matching commands above the message box while only a command is typed. A path such as
 * /home/user/app or a longer message closes the list and is sent as written.
 * `run` is called when a command that needs nothing more is picked.
 */
export function commandMenu(input, run) {
  const list = el("ul", {
    class: "chat-commands", id: "chat-commands", hidden: true,
    attrs: { role: "listbox", "aria-label": "Commands" },
  });
  let shown = [];
  let active = 0;
  let picking = false;

  const close = () => {
    shown = [];
    list.hidden = true;
    input.removeAttribute("aria-activedescendant");
    input.setAttribute("aria-expanded", "false");
  };
  const pick = ([command, , more]) => {
    close();
    picking = true;
    input.value = more ? command + " " : command;
    input.dispatchEvent(new Event("input", { bubbles: true }));
    input.focus({ preventScroll: true });
    picking = false;
    if (!more) run(command);
  };
  const draw = () => {
    list.replaceChildren(...shown.map((item, i) => el("li", {
      id: "chat-command-" + i, class: "chat-command" + (i === active ? " is-active" : ""),
      attrs: { role: "option", "aria-selected": String(i === active) },
      // Keep the focus in the message box.
      on: { mousedown: (ev) => ev.preventDefault(), click: () => pick(item) },
    }, el("strong", { text: item[0] }), el("span", { text: item[1] }))));
    list.hidden = !shown.length;
    input.setAttribute("aria-expanded", String(Boolean(shown.length)));
    if (shown.length) input.setAttribute("aria-activedescendant", "chat-command-" + active);
    list.children[active]?.scrollIntoView({ block: "nearest" });
  };

  input.setAttribute("aria-controls", "chat-commands");
  input.setAttribute("aria-expanded", "false");
  const match = () => {
    if (picking) return;
    const typed = input.value.toLowerCase();
    shown = /^\/[a-z-]*$/.test(typed) ? COMMANDS.filter(([command]) => command.startsWith(typed)) : [];
    active = 0;
    if (shown.length) draw();
    else close();
  };
  input.addEventListener("input", match);
  // The page draws the message box again while an answer arrives. The list comes back with it.
  input.addEventListener("focus", match);
  input.addEventListener("blur", close);
  input.addEventListener("keydown", (ev) => {
    if (!shown.length || ev.isComposing || ev.keyCode === 229 || ev.shiftKey || ev.altKey || ev.ctrlKey || ev.metaKey) return;
    // A command that was typed out runs at once, as if there were no list.
    if (ev.key === "Enter" && input.value.trim().toLowerCase() === shown[active][0]) return close();
    if (ev.key === "ArrowDown" || ev.key === "ArrowUp") {
      active = (active + (ev.key === "ArrowDown" ? 1 : shown.length - 1)) % shown.length;
      draw();
    } else if (ev.key === "Enter" || ev.key === "Tab") pick(shown[active]);
    else if (ev.key === "Escape") close();
    else return;
    ev.preventDefault();
    ev.stopImmediatePropagation();
  }, true);
  return list;
}
