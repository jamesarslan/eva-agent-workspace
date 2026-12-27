// Preview and copy only. Neither selecting a setup nor opening a tool starts it.
(async () => {
  const expected = EXPECTED_BATTERIES;
  const issues = [];
  const check = (ok, issue) => { if (!ok) issues.push(issue); };
  const q = sel => document.querySelector(sel);
  const wait = async (probe, message) => {
    const end = performance.now() + 5000;
    while (!probe()) {
      if (performance.now() > end) throw new Error(message);
      await new Promise(resolve => setTimeout(resolve, 16));
    }
    return probe();
  };
  location.hash = "#/connections";
  const trigger = await wait(() => q(".connections-page .studio-mast [aria-haspopup=dialog]"), "no guide on Tools");
  const guide = () => q("dialog.tool-guide[open]");
  const open = () => { trigger.focus(); trigger.click(); return guide(); };
  const original = window.fetch;
  const clipboard = Object.getOwnPropertyDescriptor(navigator, "clipboard");
  const exec = document.execCommand;
  const sent = [], copied = [];
  window.fetch = (url, opts = {}) => {
    const target = new URL(url.url || url, location.href);
    if (target.origin !== location.origin || !["GET", "HEAD"].includes(opts.method || url.method || "GET")) {
      sent.push(target.pathname);
      throw new Error("Unrequested action");
    }
    return original(url, opts);
  };
  try {
    const dialog = open();
    check(dialog.getAttribute("aria-label") === "Tool setup guide" && dialog.contains(document.activeElement), "guide focus or title");
    const body = dialog.querySelector(".studio-sheet-body");
    const list = () => [...body.querySelectorAll("details[data-battery]")];
    const options = [...body.querySelectorAll(".studio-nav button")];
    const command = () => body.querySelector(".cmd-code").textContent;
    const fit = () => check([dialog, body, ...body.querySelectorAll(".cmd-code")].every(node => node.scrollWidth <= node.clientWidth + 1), "horizontal overflow");
    const choose = i => {
      options[i].focus();
      options[i].click();
      check(options[i] === document.activeElement && options.every((b, n) => b.getAttribute("aria-pressed") === String(n === i)), "lost setup choice");
    };
    check(options.map(b => b.textContent).join() === "Manual,Balanced,All" && command() === "eva batteries", "initial inspection");
    check(list().length === expected.all.length && expected.all.every(([id, name]) =>
      list().some(item => item.dataset.battery === id && item.querySelector("strong").textContent === name)), "terminal tools differ");
    check(!list().some(row => row.open), "details expanded at launch");
    const installers = new Set(["searxng", "firecrawl", "browser", "documents", "pictures", "video", "sculta", "computer-use", "voice"]);
    for (const item of list()) {
      item.querySelector("summary").click();
      check(item.open && item.querySelector("p")?.textContent.length > 30, "missing instructions for " + item.dataset.battery);
      const code = item.querySelector(".cmd-code");
      const id = item.dataset.battery;
      check(installers.has(id) ? code?.textContent === "eva batteries install " + id : !code, "wrong installer for " + id);
      fit();
    }
    check(body.innerText.includes("Docker Engine 28") && body.innerText.includes("online engines") &&
      body.innerText.includes("C compiler") && body.innerText.includes("system permissions"), "missing setup or privacy details");
    if (innerWidth <= 560) {
      const controls = [trigger, ...dialog.querySelectorAll("button,summary")];
      check(controls.every(node => node.offsetWidth >= 44 && node.offsetHeight >= 44), "small touch target");
    }
    choose(1);
    check(list().map(row => row.dataset.battery).sort().join() === expected.balanced.slice().sort().join(), "Balanced set");
    check(command() === "eva batteries install balanced", "Balanced command");
    const copy = body.querySelector(".cmd-row button");
    Object.defineProperty(navigator, "clipboard", { configurable:true, value:{ writeText:async text => copied.push(text) } });
    copy.click();
    await wait(() => copy.textContent === "Copied", "copy");
    check(copied.join() === command(), "clipboard text");
    navigator.clipboard.writeText = async () => { throw new Error("blocked"); };
    document.execCommand = () => false;
    copy.click();
    await wait(() => copy.textContent === "Copy failed", "blocked clipboard");
    check(command() === copied[0] && getComputedStyle(body.querySelector(".cmd-code")).userSelect !== "none", "no selectable fallback");
    fit();
    choose(2);
    check(command() === "eva batteries install all" && list().length === expected.all.length, "all tools");
    fit();
    dialog.querySelector("header button").click();
    await wait(() => !guide(), "guide stayed open");
    check(document.activeElement === trigger && !sent.length, "lost focus or started setup");
    open();
    check(q("dialog.tool-guide[open] .cmd-code")?.textContent === "eva batteries", "a preview persisted a choice");
    location.hash = "#/settings";
    await wait(() => !guide(), "guide followed navigation");
  } finally {
    window.fetch = original;
    if (clipboard) Object.defineProperty(navigator, "clipboard", clipboard);
    else delete navigator.clipboard;
    document.execCommand = exec;
  }
  return issues;
})()
