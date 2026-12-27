// Another assistant, another chat or another person: what was open before must not show up there,
// and nothing that was typed may be lost.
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
  const type = (field, text) => {
    field.focus();
    field.value = text;
    field.dispatchEvent(new Event("input", { bubbles: true }));
  };
  const button = (label, root = document) => [...root.querySelectorAll("button")].find((b) => b.textContent.trim() === label);
  const chat = (title) => q(`#one-list [data-chat-title="${title}"] .chat-thread-item`);
  const open = async (title) => {
    chat(title).click();
    await wait(() => q(`#one-list [data-chat-title="${title}"] .chat-thread-item.is-active`) && q(".chat-thread .chat-msg"), title);
  };
  const names = () => all("#chat-files .chat-file-name").map((n) => n.textContent).join();
  const attach = async (name) => {
    const data = new DataTransfer();
    data.items.add(new File(["plain words"], name, { type: "text/plain" }));
    q("#chat-file-chooser").files = data.files;
    q("#chat-file-chooser").dispatchEvent(new Event("change"));
    await wait(() => names() === name, name);
  };

  await wait(() => chat("Morning check-in"), "chats");
  await open("Morning check-in");

  // An edit whose words were all removed still knows the draft it took the place of.
  await attach("plan.txt");
  await wait(() => button("Edit"), "edit");
  button("Edit").click();
  await wait(() => q("#chat-editing"), "editing");
  type(q("#chat-input"), "");
  // A prompt from Templates would replace the question that is being edited.
  location.hash = "#/templates/explain-topic";
  await wait(() => q("#template-input-topic"), "template");
  type(q("#template-input-topic"), "old notes");
  q("#template-render-btn").click();
  await wait(() => q("#template-rendered-box"), "prompt");
  check(q("#template-back-chat") && !q("#template-send-chat-btn"), "a template can take the place of an edit");
  location.hash = "#/";
  await wait(() => q("#chat-editing") && chat("General"), "back in the edit");
  chat("General").click();
  await wait(() => q('#one-list [data-chat-title="General"] .chat-thread-item.is-active') && !q(".chat-thread .chat-msg"), "General");
  await open("Morning check-in");
  check(q("#chat-editing"), "the edit is still open");
  q("#chat-edit-cancel").click();
  await wait(() => !q("#chat-editing"), "edit cancelled");
  check(!q("#chat-input").value && names() === "plan.txt", "the draft came back: " + names());

  // Another assistant gets nothing of Eva's draft, and each keeps its own.
  type(q("#chat-input"), "For Eva only");
  await open("Repository health");
  await wait(() => q("#chat-input")?.getAttribute("aria-label") === "Message Scout", "Scout");
  check(!q("#chat-input").value && !q("#chat-files") && !q("#chat-editing"), "Scout got Eva's draft");
  type(q("#chat-input"), "For Scout");
  await open("Morning check-in");
  check(q("#chat-input").value === "For Eva only" && names() === "plan.txt", "Eva's draft changed: " + q("#chat-input").value + " / " + names());
  await open("Repository health");
  check(q("#chat-input").value === "For Scout" && !q("#chat-files"), "Scout's draft changed");

  // The next person who signs in on this page sees nothing of this one.
  await open("Morning check-in");
  button("Edit").click();
  await wait(() => q("#chat-editing"), "editing again");
  q('#one-list [data-chat-title="General"] .chat-menu-btn').click();
  await wait(() => all(".menu-item").some((b) => b.textContent.trim() === "Archive"), "row menu");
  all(".menu-item").find((b) => b.textContent.trim() === "Archive").click();
  await wait(() => q("#one-list .chat-archive summary"), "archive box");
  q("#one-list .chat-archive summary").click();
  await wait(() => q("#one-list .chat-archive[open]"), "archive");
  q("#cmd-palette-btn").click();
  await wait(() => q("#cmd-palette").open, "search dialog");
  type(q("#cmd-palette-input"), "webhook backoff");
  await wait(() => all('#cmd-palette-list [role="option"]').some((n) => n.textContent.includes("Morning check-in")), "search result");
  q("#signout-btn").click();
  await wait(() => !q("#signin-view").hidden, "sign-in page");
  q("#signin-token").value = "demo-token-for-this-test";
  q("#signin-submit").click();
  await wait(() => q("#signin-view").hidden && q("#chat-input") && chat("Morning check-in"), "signed in");
  await open("Morning check-in");
  check(!q("#chat-editing") && !q("#chat-files") && !q("#chat-input").value, "the other person's message is still there");
  await open("Repository health");
  check(!q("#chat-input").value, "the other person's Scout draft is still there");
  check(!q("#cmd-palette").open && !q("#cmd-palette-input").value && !q("#cmd-palette-list").children.length, "the other person's search is still there");
  check(!q("#one-list .chat-archive").open, "the other person's archive is still open");
  return "ok";
})()
