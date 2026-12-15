// Use only the bundled preview catalog and local renderer. Never send or launch the draft.
(async () => {
  const issues = [];
  const check = (ok, issue) => { if (!ok) issues.push(issue); };
  const q = (selector) => document.querySelector(selector);
  const rows = () => document.querySelectorAll("[data-template-id]").length;
  const count = (tab) => Number(q('[data-templates-tab="' + tab + '"] span').textContent);
  const frame = () => new Promise(resolve => requestAnimationFrame(resolve));
  async function wait(probe, label) {
    for (let i = 0; i < 250; i++) {
      if (probe()) return;
      await new Promise(resolve => setTimeout(resolve, 20));
    }
    throw new Error("Timed out waiting for " + label);
  }
  function fill(selector, value, event = "input") {
    const field = q(selector);
    field.focus();
    field.value = value;
    field.dispatchEvent(new Event(event, { bubbles: true }));
  }
  function key(selector, key) {
    q(selector).focus();
    q(selector).dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));
  }
  function fits(where) {
    const host = q("#view-host");
    check(host.scrollWidth <= host.clientWidth + 1 && document.documentElement.scrollWidth <= innerWidth, where + " overflow");
  }
  const original = window.fetch.bind(window);
  let renders = 0;
  let finishRender, finishCopy;
  const copies = [];
  Object.defineProperty(navigator, "clipboard", { value: {
    writeText: text => {
      copies.push(text);
      if (copies.length === 1) return new Promise(resolve => { finishCopy = resolve; });
    },
  } });
  window.fetch = (url, opts = {}) => {
    const path = new URL(url, location.href).pathname;
    if (opts.method === "POST" && /^\/api\/local\/templates\/[^/]+\/render$/.test(path)) {
      if (++renders === 1) return new Promise(resolve => { finishRender = () => resolve(original(url, opts)); });
    } else if ((opts.method || "GET") !== "GET") {
      issues.push("unexpected write " + path);
      return Response.json({}, { status: 405 });
    }
    return original(url, opts);
  };

  q('[data-level-choice="chat"]').click();
  location.hash = "#/templates";
  await wait(() => q("#templates-show-more-note"), "Essentials");
  check(!q("[data-templates-tab]") && !q("[data-template-kind=work]") && !q("[data-template-kind=factory]"), "hidden groups");
  fill("#templates-search", "inbox-triage");
  check(rows() === 0 && q("#templates-show-more-btn"), "search included hidden entries");
  const more = q("#templates-show-more-btn");
  check(more.textContent === "Show more tools" && more.getAttribute("aria-haspopup") === "dialog", "unclear visibility change");
  more.click();
  await wait(() => q("#show-more-dialog[open]"), "tools confirmation");
  q("#show-more-cancel").click();
  check(!q("#show-more-dialog[open]") && !q("[data-templates-tab]") && !rows(), "cancel changed visibility");
  fits("Essentials");

  location.hash = "#/settings";
  await wait(() => q("#settings-level-panel"), "settings");
  q('[data-level-choice="work"]').click();
  location.hash = "#/templates";
  await wait(() => q("[data-templates-tab=all]"), "All tools");
  check(rows() >= 35 && rows() === count("all") && count("all") === count("chat") + count("work") + count("factory"), "catalog totals");
  const total = rows();
  fits("gallery");
  key("[data-templates-tab=all]", "ArrowRight");
  check(document.activeElement.dataset.templatesTab === "chat" && rows() === count("chat"), "category keyboard focus");
  fill("#templates-search", "mail-bridge");
  check(count("all") === 1 && count("work") === 1 && !rows(), "search across groups with filter");
  q("#templates-clear").click();
  check(rows() === total && document.activeElement === q("#templates-search"), "filter reset");
  fill("#templates-filter", "setup", "change");
  const missing = rows();
  check(missing > 0 && q("[data-template-id=inbox-triage]") && !q("[data-template-id=explain-topic]"), "needs setup");
  fill("#templates-filter", "ready", "change");
  check(rows() + missing === total && q("[data-template-id=explain-topic]"), "readiness counts");
  key("#templates-search", "Escape");
  fill("#templates-search", " TRIAGE  MAIL-bridge ");
  key("#templates-search", "Enter");
  await wait(() => q("#template-missing-needs"), "missing plugin");
  check(q('#template-missing-needs a[href="#/plugins"]') && !q('#template-missing-needs a[href="#/models"]'), "unmet setup links");
  check(q("#template-input-mailbox").value === "Primary" && !renders, "default without preview");
  fits("needs");
  q("#template-detail-close").click();
  await wait(() => !q("#template-detail-panel"), "return to catalog");
  await frame();
  check(rows() === 1 && document.activeElement.dataset.templateId === "inbox-triage", "keep search and focus");
  key("#templates-search", "Escape");
  check(rows() === total, "clear search");

  location.hash = "#/templates/explain-topic";
  await wait(() => q("#template-input-topic"), "direct link");
  const preview = () => q("#template-render-btn").click();
  const topic = "#template-input-topic";
  fill(topic, "   ");
  preview();
  check(!renders && !q(topic).validity.valid, "blank required value");
  fill(topic, "old notes");
  preview();
  await wait(() => finishRender, "pending preview");
  fill(topic, "fresh notes");
  finishRender();
  await wait(() => !q("#template-render-btn").disabled, "ignore stale preview");
  check(!q("#template-rendered-box") && document.activeElement === q(topic), "stale preview or lost focus");
  preview();
  await wait(() => q("#template-copy-btn"), "fresh preview");
  q("#template-copy-btn").click();
  await wait(() => finishCopy, "pending copy");
  fill(topic, "<b>an edited topic</b>");
  check(!q("#template-rendered-box"), "edited prompt invalidation");
  finishCopy();
  await frame();
  preview();
  await wait(() => q("#template-rendered-text"), "edited preview");
  const prompt = q("#template-rendered-text").textContent;
  check(!q("#template-rendered-text b") && prompt.includes("<b>an edited topic</b>"), "plain text preview");
  check(q("#template-copy-btn").textContent === "Copy prompt", "stale copy");
  q("#template-send-chat-btn").click();
  await wait(() => q("#chat-input")?.value === prompt, "draft handoff");
  const draft = "Keep my current draft";
  fill("#chat-input", draft);
  location.hash = "#/templates/meeting-actions";
  await wait(() => q("#template-input-notes"), "second template");
  fill("#template-input-notes", "We will review " + "X".repeat(400));
  preview();
  await wait(() => q("#template-back-chat"), "protected Chat");
  await frame();
  check(!q("#template-send-chat-btn"), "overwrite action present");
  const bottom = q("#bottom-bar")?.getBoundingClientRect().top || innerHeight;
  check(q("#template-copy-btn").getBoundingClientRect().bottom <= bottom + 1, "preview actions covered by navigation");
  fits("protected draft");
  if (innerWidth <= 390) {
    const prompt = q("#template-rendered-text");
    const expand = q("#template-expand");
    check(!expand.hidden && prompt.scrollHeight > prompt.clientHeight, "long prompt disclosure");
    expand.click();
    check(expand.getAttribute("aria-expanded") === "true" && prompt.scrollHeight === prompt.clientHeight, "expand long prompt");
    expand.click();
  }
  q("#template-copy-btn").click();
  await wait(() => q("#template-copy-btn").textContent === "Copied", "copy");
  check(copies.length === 2 && copies[1] === q("#template-rendered-text").textContent, "copy text");
  q("#template-back-chat").click();
  await wait(() => q("#chat-input")?.value === draft, "original draft");
  check(renders === 4, "unexpected preview requests");

  // A second visit must wait for its own plan even if an old plan was actionable.
  location.hash = "#/packs";
  const toggle = () => q("#pack-toggle-coding-helper");
  await wait(toggle, "Packs");
  fits("packs");
  toggle().focus();
  toggle().click();
  await wait(() => q("#pack-setup-coding-helper"), "preview plan");
  check(document.activeElement === toggle(), "plan lost keyboard focus");
  toggle().click();
  const fetchPreview = window.fetch;
  const pending = [];
  window.fetch = (url, opts = {}) => {
    if (new URL(url, location.href).pathname === "/api/local/packs/coding-helper/plan") {
      return new Promise(resolve => pending.push(resolve));
    }
    return fetchPreview(url, opts);
  };
  toggle().click();
  await wait(() => pending.length === 1, "refresh");
  check(!q("#pack-setup-coding-helper") && q('#pack-plan-coding-helper[aria-busy="true"]'), "old plan still actionable");
  toggle().click();
  toggle().click();
  await wait(() => pending.length === 2, "second refresh");
  pending[1](Response.json({ can_apply: false, refusal: "Current plan" }));
  await wait(() => q("#pack-plan-coding-helper").textContent.includes("Current plan"), "new plan");
  pending[0](Response.json({ can_apply: true, steps: [{ description: "Older plan" }] }));
  await frame();
  check(q("#pack-setup-coding-helper")?.disabled && !q("#pack-plan-coding-helper").textContent.includes("Older plan"),
    "late response replaced the reviewed plan");
  q("#pack-toggle-heavy-vision").click();
  await wait(() => q("#pack-no-local-heavy-vision"), "model choice");
  q("#pack-no-local-heavy-vision").focus();
  q("#pack-no-local-heavy-vision").click();
  await wait(() => q("#pack-plan-heavy-vision").textContent.includes("Setting up without"), "choice updated");
  check(document.activeElement === q("#pack-no-local-heavy-vision"), "choice lost keyboard focus");
  fits("pack plan");
  return issues;
})()
