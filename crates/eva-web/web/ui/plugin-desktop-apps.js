// Choose one app of this computer. Eva reads the names of the apps when this list is open.
import { el } from "./dom.js";
import { detectSecrets } from "./secrets.js";

export function validApp(name) {
  return /^\p{L}[\p{L}0-9 -]{0,47}$/u.test(name) && !/^sk-/i.test(name) && !detectSecrets(name).length;
}

const same = (a, b) => a.toLowerCase() === b.toLowerCase();
const missing = name => "There is no app called " + name + " on this Mac.";

export function appPicker(value = "") {
  // Null until Eva has read them, and where it cannot.
  let apps = null;
  const input = el("input", { id: "desktop-app", type: "text", maxLength: 80, autocomplete: "off", spellcheck: false, value, placeholder: "Calculator" });
  const list = el("div", { class: "desktop-apps", attrs: { role: "radiogroup", "aria-label": "Apps on this computer" }, hidden: true });

  function row(app) {
    const pick = el("input", { type: "radio", name: "desktop-app-choice", value: app.name, checked: same(app.name, input.value.trim()) });
    pick.addEventListener("change", () => { input.value = app.name; });
    return el("label", {}, pick, el("span", { text: app.name }), app.running && el("small", { text: "Running" }));
  }
  function draw() {
    if (!apps) return;
    const typed = input.value.trim(), has = name => name?.toLowerCase().includes(typed.toLowerCase());
    // A finished choice shows the whole list again.
    const fits = find() ? apps : apps.filter(app => has(app.name) || has(app.also));
    list.replaceChildren(...(fits.length ? fits.map(row) : [el("p", { class: "hint", attrs: { role: "status" }, text: missing(typed) })]));
    list.querySelector(":checked")?.parentElement.scrollIntoView({ block: "nearest" });
  }
  const find = () => apps?.find(app => [app.name, app.also].some(name => name && same(name, input.value.trim())));
  input.addEventListener("input", draw);

  return {
    input,
    node: el("div", { class: "desktop-app-picker" },
      el("label", { class: "field" }, el("span", { class: "field-label", text: "App" }), input), list),
    set(name) { input.value = name; draw(); },
    fill(names) {
      apps = names;
      list.hidden = !apps;
      if (apps) input.placeholder = "Search";
      draw();
    },
    // The name to use, or what is wrong with it. An empty list has said already that there is no such app.
    choice() {
      const typed = input.value.trim();
      if (!apps) return validApp(typed) ? { name: typed } : { problem: "Enter the exact app name using letters, numbers, spaces or hyphens." };
      const app = find();
      if (app) return { name: app.name };
      if (!list.querySelector("input")) return { said: true };
      return { problem: typed ? missing(typed) + " Choose one from the list." : "Choose an app from the list." };
    },
  };
}
