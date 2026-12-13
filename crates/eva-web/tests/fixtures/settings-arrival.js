// Resolve the first check after the composer is usable. Opening a local
// command or typing a draft must take precedence over a delayed redirect.
(async () => {
  const action = "__ACTION__";
  const original = window.fetch;
  const wait = async (probe) => {
    for (let i = 0; i < 250; i++) {
      if (probe()) return;
      await new Promise(resolve => setTimeout(resolve, 20));
    }
    throw new Error("First visit never settled");
  };
  let release, checking = false, loaded = false, wrote = false;
  const gate = new Promise(resolve => { release = resolve; });
  window.fetch = async (url, opts = {}) => {
    const path = new URL(url, location.href).pathname;
    if ((opts.method || "GET") !== "GET") wrote = true;
    if (path === "/api/local/lanes" && location.hash === "#/") {
      checking = true;
      await gate;
    }
    if (path === "/api/questions") loaded = true;
    return original.call(window, url, opts);
  };
  try {
    location.hash = "#/";
    const input = () => document.querySelector("#chat-input");
    await wait(() => checking && input());
    const text = action === "preview" ? "/inställningar Öppna Idag först" : "Explain the first step";
    if (action !== "untouched") {
      input().value = text;
      input().dispatchEvent(new Event("input", { bubbles: true }));
    }
    if (action === "preview") {
      input().dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", cancelable: true }));
      if (!document.querySelector("#guide-apply")) return "no preview";
    }
    release();
    await wait(() => loaded || location.hash === "#/first-steps");
    if (wrote || localStorage.getItem("eva.start") || localStorage.getItem("eva.firstSteps.skipped")) {
      return "unexpected write";
    }
    if (action === "untouched") return location.hash === "#/first-steps" ? "ok" : "missing setup";
    if (location.hash !== "#/") return "setup interrupted " + action;
    if (action === "draft") return input().value === text ? "ok" : "lost draft";
    return document.querySelector("dialog.settings-guide[open] #guide-apply") ? "ok" : "lost preview";
  } finally {
    release();
    window.fetch = original;
  }
})()
