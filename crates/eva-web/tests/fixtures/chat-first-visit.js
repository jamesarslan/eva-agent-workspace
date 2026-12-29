(async () => {
  // Enter in a browser that was never here, and Enter before the chats of another agent are there.
  const q = (s) => document.querySelector(s);
  const seen = () => "\nsent: " + JSON.stringify(daemon.posts) + "\n" + (q(".chat-view")?.innerText || "").slice(-600);
  const check = (ok, message) => { if (!ok) throw Error(message + seen()); };
  const wait = async (fn, label) => {
    const end = Date.now() + 30000;
    while (!fn()) {
      if (Date.now() > end) throw Error("timeout: " + label + seen());
      await new Promise((done) => setTimeout(done, 15));
    }
  };
  const box = () => q("#chat-input"), thread = () => q(".chat-thread")?.innerText || "";
  const write = (text) => { box().value = text; box().dispatchEvent(new Event("input", { bubbles: true })); };
  const enter = () => box().dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));

  // The page starts a new chat here, and the message goes there by itself.
  write("Hello there"); enter();
  daemon.held["/api/overview"].go();
  // What this computer allows arrives last. The message waits for it and then names the access in the box.
  await wait(() => daemon.threadsRead > 0 && q("#one-list")?.innerText.includes("Pears"), "the saved chats");
  check(!daemon.posts.length && Object.keys(daemon.chats).length === 2, "it went before the access was known");
  daemon.held["/api/local/work-level"].go();
  await wait(() => thread().includes("Answer to Hello there") && !q("#chat-stop-btn"), "the first answer");
  check(daemon.posts.length === 1 && daemon.posts[0].right && daemon.posts[0].access === "usual" && !box().value, "it did not go once");

  // The same for another agent whose chats are still on their way. It is not written into its latest chat.
  location.hash = "#/agents";
  await wait(() => q('.agent-card[data-agent="scout"]'), "Scout on Agents");
  daemon.hold("threads");
  [...q('.agent-card[data-agent="scout"]').querySelectorAll("button")].find((b) => b.textContent.trim() === "Chat").click();
  await wait(() => q(".chat-space-title")?.textContent.includes("Scout") && box(), "Scout");
  write("Hello Scout"); enter();
  daemon.held.threads.go();
  await wait(() => thread().includes("Answer to Hello Scout"), "the answer of Scout");
  check(daemon.posts.length === 2 && daemon.posts[1].right && !thread().includes("Hello there"), "it went to a chat that nobody saw");
  write("Private draft for Scout");
  q(".chat-space-edit").click();
  const choices = [...document.querySelectorAll('[role="menu"][aria-label="Switch agent"] [role="menuitem"]')];
  check(choices.find(b=>b.textContent.trim()==="Scout")?.getAttribute("aria-disabled")==="true", "current agent missing");
  choices.find(b=>b.textContent.trim()==="Eva").click();
  await wait(() => q(".chat-space-edit")?.textContent.includes("Eva") && box(), "Eva in Chat");
  check(!location.hash.includes("agents") && !box().value && !thread().includes("Hello Scout") && daemon.posts.length===2,
    "switch carried over another agent's draft or history");
  return "ok";
})()
