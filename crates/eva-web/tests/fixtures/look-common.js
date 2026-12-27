const q = (s, root = document) => root.querySelector(s);
const all = (s, root = document) => [...root.querySelectorAll(s)];
const check = (ok, what) => { if (!ok) throw new Error(innerWidth + "px: " + what); };
const pause = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
const frame = () => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
const wait = async (probe, hint) => {
  const until = performance.now() + 7000;
  while (!probe()) {
    if (performance.now() > until) throw new Error(innerWidth + "px: Waiting for " + hint);
    await pause(16);
  }
  return probe();
};
const seen = (node) => Boolean(node?.checkVisibility() && node.getBoundingClientRect().width);
const press = (key, extra = {}, target = document.activeElement) =>
  target.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, ...extra }));
