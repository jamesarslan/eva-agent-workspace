// Runs inside an async function in the real page. Only the listed answers are replaced.
const q = (s, root = document) => root.querySelector(s);
const check = (ok, why) => { if (!ok) throw Error(innerWidth + "px: " + why); };
const wait = async (probe, label) => {
  const until = performance.now() + 8000;
  while (!probe()) {
    if (performance.now() > until) throw Error(innerWidth + "px: waiting for " + label + " at " + location.hash + "\n" + (q("#main-content")?.innerText || "").slice(-300) + "\n" + calls.map(c => c.path).join("\n"));
    await new Promise(resolve => setTimeout(resolve, 16));
  }
  return probe();
};
const button = (text, root = document) => [...root.querySelectorAll("button")].find(b => b.textContent.trim() === text);
const press = (text, root) => {
  const node = button(text, root);
  check(node && !node.disabled, "no usable button " + text);
  node.click();
};
const type = (input, text) => {
  input.value = text;
  input.dispatchEvent(new InputEvent("input", { bubbles: true, inputType: "insertText", data: "x" }));
};
const fit = node => check(node.scrollWidth <= node.clientWidth + 1 && document.documentElement.scrollWidth <= innerWidth + 1, "overflow");
// Key-shaped values are made here, so no file holds one.
const made = (length, set) => {
  let seed = 20261222n, out = "";
  for (let i = 0; i < length; i++) {
    seed = (seed * 1103515245n + 12345n) % (1n << 31n);
    out += set[Number((seed >> 16n) % BigInt(set.length))];
  }
  return out;
};
const letters = "AbCdEfGhJkLmNpQrStUvWxYz", hex = "0a1b2c3d4e5f6789";
const values = {
  wordy: ["demo", "made", "up", "key", "000"].join("-"),
  brave: "BSA" + made(28, letters + "23456789"), mixed32: made(32, letters + "23456789"), letters24: made(24, letters),
  base64: made(20, "a1B2c3D4e5F6g7") + "+" + made(12, "Q9w8E7r6T5") + "/" + made(10, "z1X2c3V4b5") + "=",
  hex32: made(32, hex), sha40: made(40, hex), sha64: made(64, hex), hex64: made(64, hex), uuid: "650178eb-9565-4d24-be08-a604f78eac02",
};
const answers = {}, calls = [], real = window.fetch;
window.fetch = async (url, opts = {}) => {
  const u = new URL(url, location.href);
  if (u.origin !== location.origin) throw Error("external request");
  const method = opts.method || "GET", raw = typeof opts.body === "string" ? opts.body : "";
  if (method !== "GET") calls.push({ path: u.pathname, raw });
  const answer = answers[method + " " + u.pathname];
  return answer ? Response.json(await answer(raw ? JSON.parse(raw) : null, () => real(url, opts).then(r => r.json()))) : real(url, opts);
};
const lockShape = /\$\$[A-Z0-9_]+_[A-F0-9]{8}:L\$\$/;
