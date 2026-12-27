// The pages that belong to Settings, as rows on top of it.
import { el } from "./dom.js";
import { icon, panel } from "./components.js";

const PAGES = [
  ["models", "Models", "Accounts, keys, your own model servers, and which model answers first", "#/models"],
  ["machines", "Computers", "Your other computers and what runs there", "#/machines"],
  ["computer", "This computer", "Its hardware and the models that run here", "#/computer"],
  ["runs", "Usage", "Messages, tokens and skills by agent", "#/usage"],
  ["routines", "Routines", "What Eva does every day or week", "#/routines"],
  ["terminal", "Terminal", "A command window in this page", "#/terminal"],
  ["first-steps", "First steps", "The guide for a new Eva", "#/first-steps"],
];

export function settingsLinks() {
  const box = panel("Pages", { id: "settings-pages-panel" });
  box.body.append(el("ul", { class: "tool-list" }, PAGES.map(([sign, title, about, href]) =>
    el("li", {}, el("a", { class: "tool-row", href }, icon(sign),
      el("span", { class: "studio-stack" }, el("strong", { text: title }), el("span", { class: "studio-sub", text: about })),
      icon("forward"))))));
  return box.el;
}
