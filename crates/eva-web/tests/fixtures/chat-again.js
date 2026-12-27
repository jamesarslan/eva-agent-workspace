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
  const type = (text) => {
    const input = q("#chat-input");
    input.focus();
    input.value = text;
    input.dispatchEvent(new Event("input", { bubbles: true }));
  };
  const button = (label, root = document) => [...root.querySelectorAll("button")].find((b) => b.textContent.trim() === label);
  const item = (title) => q(`#one-list .chat-thread-row[data-chat-title="${title}"] .chat-thread-item`);
  const open = async (title) => {
    item(title).click();
    await wait(() => item(title)?.classList.contains("is-active") && q(".chat-thread .chat-msg"), title);
  };

  await wait(() => item("Morning check-in"), "chats");
  await open("Morning check-in");
  const sent = [];
  const real = window.fetch;
  window.fetch = (input, init) => {
    if (String(input).endsWith("/stream")) sent.push({ ...JSON.parse(init.body), latest: init.headers["X-Eva-Latest-Message-Id"] });
    return real(input, init);
  };
  const messages = () => all(".chat-thread [data-message-id]");
  const idle = () => q("#chat-send-btn") && messages().length === 2 && button("Edit", messages()[0]) && button("Regenerate", messages()[1]);
  await wait(idle, "actions");
  check(messages().every((m) => m.querySelector(".chat-copy")), "every message can be copied");
  check(!button("Edit", messages()[1]) && !button("Regenerate", messages()[0]), "actions of the last exchange");

  // The same question again: one new answer in the place of the old one.
  type("a draft that stays");
  button("Regenerate").click();
  await wait(() => sent.length === 1 && idle() && !q('[data-message-id="1"]'), "answered again");
  check(sent[0].message === "What finished overnight?" && sent[0].replace_from === 1 && sent[0].latest === "2",
    "request: " + JSON.stringify(sent[0]));
  check(q("#chat-input").value === "a draft that stays", "the draft stays");

  // Edit, change your mind, then edit and send.
  button("Edit").click();
  await wait(() => q("#chat-editing") && q("#chat-input").value === "What finished overnight?", "editing");
  q("#chat-edit-cancel").click();
  await wait(() => !q("#chat-editing") && q("#chat-input").value === "a draft that stays", "edit cancelled");
  button("Edit").click();
  await wait(() => q("#chat-editing"), "editing again");
  type("What failed overnight?");
  q("#chat-send-btn").click();
  await wait(() => sent.length === 2 && idle() && messages()[0].textContent.includes("What failed overnight?"), "edited");
  check(!q("#chat-editing") && q("#chat-input").value === "a draft that stays", "the draft is back");
  check(!q(".chat-thread").textContent.includes("What finished overnight?"), "the old question is gone");
  return "ok";
})()
