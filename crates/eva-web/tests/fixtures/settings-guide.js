// Evaluate in the isolated NothingSetUp preview. A model and its provider
// are deliberately unavailable, and no server writes are needed.
(async () => {
  const issues = [];
  const query = (selector) => document.querySelector(selector);
  const check = (ok, issue) => { if (!ok) issues.push(issue); };
  const wait = async (probe, label) => {
    for (let i = 0; i < 250; i++) {
      if (probe()) return;
      await new Promise((resolve) => setTimeout(resolve, 20));
    }
    throw new Error("Timed out waiting for " + label);
  };
  const dialog = () => query("dialog.settings-guide[open]");
  const result = () => query("#guide-result").innerText;
  const type = (selector, text) => {
    const field = query(selector);
    field.value = text;
    field.dispatchEvent(new Event("input", { bubbles: true }));
  };
  const preview = (text) => {
    type("#guide-prompt", text);
    query("#guide-preview").click();
  };
  const close = () => dialog().dispatchEvent(new Event("cancel", { cancelable: true }));
  const command = (text) => {
    type("#chat-input", text);
    query("#chat-input").dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", cancelable: true }));
    check(dialog()?.open && !query("#chat-input").value, "command should open the guide and clear the draft");
  };
  const fetchPreview = window.fetch.bind(window);
  const examples = () => Array.from(document.querySelectorAll(".guide-examples button"));
  const visibleExamples = () => examples().filter((button) => button.getClientRects().length);
  window.fetch = (url, opts = {}) => {
    if ((opts.method || "GET") !== "GET") {
      issues.push("guide attempted a server write");
      return Promise.reject(new Error("No writes allowed"));
    }
    if (String(url).includes("synthetic-marker")) issues.push("command text sent over the network");
    return fetchPreview(url, opts);
  };
  try {
    query("#settings-guide-open").click();
    check(dialog().contains(document.activeElement), "dialog focus");
    check(!query("#guide-apply"), "opening help must not offer a blind save");
    check(visibleExamples().length === 3 && !query(".guide-more").open, "three examples on entry");
    check(query("#guide-prompt").maxLength === -1, "the browser must not truncate a compound request");
    for (const language of ["en", "sv"]) {
      if (dialog().lang !== language) query(".settings-guide .dialog-head button").click();
      check(dialog().lang === language, "switch language");
      const names = examples().map((button) => button.textContent);
      check(names.length === 12 && new Set(names).size === 12, "example count");
      for (const [i, name] of names.entries()) {
        query(".guide-more summary").click();
        check(visibleExamples().length === 12, "expand examples in " + language);
        visibleExamples().find((button) => button.textContent === name).click();
        check(query("#guide-result a, #guide-result dl") && dialog().lang === language, "example " + language + " " + i);
        check(!visibleExamples().length && !query(".guide-more").open, "focus on the chosen example");
        const body = query(".settings-guide .dialog-body");
        check(body.scrollHeight <= body.clientHeight + 1, "review fits without scrolling " + language + " " + i);
        check(dialog().scrollWidth <= dialog().clientWidth + 1, "dialog overflow");
        check(query("#guide-result").scrollWidth <= query("#guide-result").clientWidth + 1, "proposal overflow");
      }
    }
    const mixed = "Dark mode" + " ".repeat(190) + "and change permissions";
    preview(mixed);
    check(!query("#guide-apply, #guide-result a"), "a valid prefix followed by another request cannot be applied");
    preview("/inställningar Mörkt läge" + " ".repeat(245) + "och ändra säkerheten");
    check(dialog().lang === "sv" && result().includes("240") && !query("#guide-apply, #guide-result a"),
      "overlong Swedish requests explain the limit");
    check(!localStorage.getItem("eva.start") && !localStorage.getItem("eva.level"), "examples cannot save settings");
    close();
    query("#first-steps-skip").click();
    await wait(() => query("#chat-input"), "Chat");
    const initial = localStorage.getItem("eva.theme");
    command("/settings Please switch to dark mode");
    check(dialog().lang === "en" && result().includes("Current") && result().includes("Proposed") &&
      result().includes("Dark") && localStorage.getItem("eva.theme") === initial, "English preview");
    close();
    check(localStorage.getItem("eva.theme") === initial, "cancel must discard the proposal");
    command("/settings Kan du byta till mörkt läge?");
    check(dialog().lang === "sv" && result().includes("Förslag") && result().includes("Mörkt"), "Swedish preview");
    query("#guide-apply").click();
    check(localStorage.getItem("eva.theme") === "dark" &&
      document.documentElement.dataset.themeChoice === "dark", "explicit theme save");
    preview("Use light mode");
    type("#guide-prompt", "Use system theme");
    check(!query("#guide-apply"), "editing invalidates the previous proposal");
    query("#guide-preview").click();
    query("#guide-apply").click();
    check(localStorage.getItem("eva.theme") === "system", "system appearance saved");
    const root = document.documentElement;
    const before = [root.dataset.theme, root.dataset.themeChoice, root.dataset.level, root.dataset.levelExplicit].join();
    const { getItem, setItem, removeItem } = Storage.prototype;
    const attempts = [];
    try {
      Storage.prototype.setItem = Storage.prototype.removeItem = function (key) {
        attempts.push(key);
        throw new DOMException("Test storage blocked", "QuotaExceededError");
      };
      for (const text of ["Dark mode", "Open Today first", "Show more options"]) {
        preview(text);
        query("#guide-apply").click();
        check(result().includes("couldn’t save") && !query("#guide-apply"), "blocked save " + text);
        check([root.dataset.theme, root.dataset.themeChoice, root.dataset.level, root.dataset.levelExplicit].join() === before,
          "a blocked save changed the live appearance or sidebar");
      }
      preview("Dark mode");
      Storage.prototype.getItem = () => { throw new DOMException("Test reads blocked", "SecurityError"); };
      query("#guide-apply").click();
      check(result().includes("storage"), "storage blocked after preview");
      preview("Öppna Idag först");
      check(!query("#guide-apply, #guide-result dl") && result().includes("lagring"), "no fabricated preview on blocked reads");
      preview("Browse skills");
      check(query("#guide-result a")?.hash === "#/plugins?tab=kits", "shortcuts remain available");
    } finally {
      Object.assign(Storage.prototype, { getItem, setItem, removeItem });
    }
    check(attempts.join() === "eva.theme,eva.start,eva.level", "only one intended write per confirmation");
    close();
    command("/inställningar Öppna Idag först");
    check(!localStorage.getItem("eva.start") && result().includes("Idag") && result().includes("Chatt"), "start page preview");
    preview("Change my start page to Today");
    check(dialog().lang === "en" && result().includes("Today"), "English start page phrase");
    preview("Kan du byta startsida till Idag?");
    check(dialog().lang === "sv" && result().includes("Idag"), "Swedish start page phrase");
    query("#guide-apply").click();
    check(localStorage.getItem("eva.start") === "today" && location.hash === "#/", "no automatic redirect");
    try {
      Storage.prototype.removeItem = () => {};
      preview("Open Chat first");
      query("#guide-apply").click();
      check(result().includes("couldn’t save") && localStorage.getItem("eva.start") === "today",
        "silently ignored start page removal must not report success");
    } finally {
      Storage.prototype.removeItem = removeItem;
    }
    preview("Open Chat first");
    localStorage.removeItem("eva.start");
    query("#guide-apply").click();
    check(result().includes("Preview it again"), "stale proposal rejected");
    preview("Visa fler verktyg");
    check(!localStorage.getItem("eva.level") && result().includes("Alla val"), "sidebar preview");
    query("#guide-apply").click();
    check(localStorage.getItem("eva.level") === "work", "sidebar save");
    close();
    for (const text of ["/settings do not use light mode", "/settings dark mode and show more tools",
      "/settings raise permissions synthetic-marker", "/inställningar ändra säkerhetsnivån",
      "/settings light mode" + " ".repeat(250) + "and change permissions"]) {
      command(text);
      check(!query("#guide-apply, #guide-result a") && !document.body.innerText.includes("synthetic-marker"),
        "unknown, mixed and permission requests stay local and inert");
      close();
    }
    check(!JSON.stringify([localStorage, sessionStorage, location.href]).includes("synthetic-marker"), "raw input persisted");
    command("/inställningar Lär Eva en rutin");
    check(dialog().lang === "sv" && result().includes("Inget installeras") &&
      query("#guide-result a")?.hash === "#/templates/draft-skill", "Swedish skill preview");
    preview("Teach Eva a task");
    check(dialog().lang === "en" && !query("#guide-apply"), "skill drafts hand off without a save");
    query("#guide-result a").click();
    await wait(() => query("#template-detail-title")?.innerText.includes("skill draft"), "skill destination");
    check(!dialog(), "guide closed on opening a skill draft");
    location.hash = "#/";
    await wait(() => query("#chat-input"), "return to Chat");
    command("/settings show me skills");
    query("#guide-result a").click();
    await wait(() => query('[role=tab][data-plugin-page="kits"][aria-selected=true]')?.getAttribute("aria-label") === "Starter kits", "skills destination");
    check(!dialog(), "guide closed on navigation");
    location.hash = "#/settings";
    await wait(() => query("#settings-guide-open"), "Settings entry");
    query("#settings-guide-open").click();
    preview("Lägg till ett modellkonto");
    check(query("#guide-result a")?.hash === "#/models" && location.hash === "#/settings" &&
      result().includes("OpenRouter Free") && result().includes("Add an account") && !query("#guide-apply"),
      "link to review account setup without a change");
    preview("Connect WhatsApp Business");
    check(query("#guide-result a")?.hash === "#/settings?section=messaging" &&
      result().includes("Practice commands") && !query("#guide-apply"), "messaging shortcut");
    query("#guide-result a").click();
    await wait(() => query("#settings-cat-messaging")?.getAttribute("aria-current") === "page" &&
      query(".msg-provider"), "open Messaging directly from the guide");
    check(!query("#settings-messaging-panel input"), "the guide opened a credential form");
    query("#settings-guide-open").click();
    preview("Help me get started");
    check(query("#guide-result a")?.hash === "#/first-steps" && !query("#guide-apply"), "setup shortcut");
    location.hash = "#/first-steps";
    await wait(() => !dialog() && query("#first-steps-skip"), "dismiss on route change");
  } catch (error) {
    issues.push(error.message, location.hash);
  } finally {
    window.fetch = fetchPreview;
  }
  return issues;
})()
