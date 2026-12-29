(async () => {
  const q = (s) => document.querySelector(s);
  const all = (s) => [...document.querySelectorAll(s)];
  const check = (ok, message) => { if (!ok) throw Error(message); };
  const wait = async (fn, label) => {
    const end = Date.now() + 8000;
    while (!fn()) {
      if (Date.now() > end) throw Error("timeout: " + label + "\n" + (q(".chat-view")?.innerText || "").slice(0, 600));
      await new Promise((done) => setTimeout(done, 15));
    }
  };
  const questions = () => all(".chat-prompt-btn").map((b) => b.textContent);
  let sent = 0;
  const real = window.fetch;
  window.fetch = (input, init) => {
    if (/\/chat(?:\/routed)?(?:\/stream)?$/.test(String(input))) sent += 1;
    return real(input, init);
  };

  const seen = new Map();
  for (const [id, name, heading] of [
    ["eva", "Eva", "What are we working on?"],
    ["scout", "Scout", "What should Scout do?"],
    ["builder", "Builder", "What should Builder do?"],
  ]) {
    location.hash = "#/agents";
    await wait(() => q(`.agent-card[data-agent="${id}"]`), "agent card " + id);
    [...q(`.agent-card[data-agent="${id}"]`).querySelectorAll("button")].find((b) => b.textContent.trim() === "Chat").click();
    await wait(() => q("#chat-input")?.getAttribute("aria-label") === "Message " + name && q(".chat-thread > .chat-empty:only-child") && questions().length, "greeting of " + name);
    check(q(".chat-empty-title")?.textContent.trim() === heading, name + " heading: " + q(".chat-empty-title")?.textContent);
    const listed = questions();
    check(listed.length >= 3 && listed.length <= 4, name + " offers " + listed);
    check(![...seen.values()].includes(listed.join()), name + " repeats another agent: " + listed);
    seen.set(name, listed.join());
    const lines = q(".chat-empty").innerText.split("\n").map((l) => l.trim()).filter(Boolean);
    check(new Set(lines).size === lines.length, "the same line twice: " + lines);
    check(document.documentElement.scrollWidth <= innerWidth, "page wider than the screen");
    if (id === "eva") {
      await wait(() => q(".chat-start-tools"), "tools for this chat");
      q(".chat-start-tools").click();
      await wait(() => q("#chat-plugins[open] [data-tool-group=skills]"), "skills in this chat");
      q("#chat-plugins button").click();
      await wait(() => !q("#chat-plugins[open]"), "back to the draft");
      check(!q("#chat-input").value && !sent, "reviewing tools changed or sent the draft");
    }
  }

  // A question fills the message box and waits for the person.
  q(".chat-prompt-btn").click();
  const input = q("#chat-input");
  const draft = input.value;
  check(draft.length > 20 && document.activeElement === input && input.selectionStart === draft.length, "draft: " + draft);
  await wait(() => !q("#chat-send-btn").disabled, "the question can be sent");
  check(sent === 0, "nothing is sent by itself");
  check(getComputedStyle(q(".chat-prompts")).visibility === "hidden", "the questions step aside for a draft");
  all(".chat-prompt-btn")[1].click();
  check(q("#chat-input").value === draft, "a draft is never replaced");
  // The page can have drawn the box again since then.
  const box = q("#chat-input");
  box.value = "";
  box.dispatchEvent(new Event("input", { bubbles: true }));
  check(getComputedStyle(q(".chat-prompts")).visibility === "visible", "the questions come back");
  return "ok";
})()
