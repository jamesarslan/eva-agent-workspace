// Shared by the drafts checks. Runs inside an async function in the real page. Only the listed
// answers are replaced, so no account, computer or session can be created.
const q = (s, root = document) => root.querySelector(s);
const check = (ok, why) => { if (!ok) throw Error(why); };
const wait = async (probe, label) => {
  const until = performance.now() + 7000;
  while (!probe()) {
    if (performance.now() > until) throw Error("Waiting for " + label + " at " + location.hash);
    await new Promise(resolve => setTimeout(resolve, 16));
  }
  return probe();
};
const top = () => [...document.querySelectorAll("dialog[open]")].pop();
const button = (text, root = top() || document) =>
  [...root.querySelectorAll("button, a")].find(b => b.textContent.trim() === text);
const press = (text, root) => {
  const node = button(text, root);
  check(node && !node.disabled, "no usable button " + text);
  node.click();
};
const field = (label, root = top() || document) => q('[aria-label="' + label + '"]', root);
const type = (node, value, event = new Event("input", { bubbles: true })) => {
  check(node && !node.disabled, "no usable field for " + value);
  node.value = value;
  node.dispatchEvent(event);
};
// One key at a time. The paste guard does not replace a secret that was typed by hand.
const byHand = () => new InputEvent("input", { bubbles: true, inputType: "insertText", data: "x" });
const choose = (node, value) => {
  check(node && !node.disabled, "no usable list for " + value);
  node.value = value;
  check(node.value === value && !node.selectedOptions[0].disabled, "unavailable choice " + value);
  node.dispatchEvent(new Event("change", { bubbles: true }));
};
// The browser fires cancel, then closes the dialog.
const escape = (dialog = top()) => {
  if (dialog.dispatchEvent(new Event("cancel", { cancelable: true }))) dialog.close();
};
const bar = () => (q("#draft-bar").hidden ? "" : q("#draft-bar").textContent);
const stored = () => Object.keys(sessionStorage).filter(k => k.startsWith("eva.draft.")).map(k => sessionStorage[k]).join("\n");
const fit = () => check(document.documentElement.scrollWidth <= innerWidth + 1, "overflow at " + location.hash);
const back = async (label) => {
  const link = await wait(() => q("#draft-return"), "the way back");
  check(link.textContent.trim() === "Back to " + label, "wrong way back: " + link.textContent);
  check(document.querySelectorAll("#draft-return, #models-back").length === 1, "two ways back at once");
  check(link.getBoundingClientRect().height >= 24, "the way back is hidden");
  fit();
  link.click();
};
const answers = {}, calls = [], real = window.fetch;
window.fetch = async (url, opts = {}) => {
  const u = new URL(url, location.href);
  if (u.origin !== location.origin) throw Error("external request");
  const method = opts.method || "GET";
  const answer = answers[method + " " + u.pathname];
  if (!answer) return real(url, opts);
  const body = opts.body ? JSON.parse(opts.body) : null;
  calls.push({ path: u.pathname, method, body, query: u.search });
  return answer(body, () => real(url, opts).then(r => r.json()), u);
};
