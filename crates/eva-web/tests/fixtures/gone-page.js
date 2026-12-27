// An old address of a page that Eva no longer has opens the chats and says so in one sentence.
(async () => {
  const $ = sel => document.querySelector(sel);
  const check = (v, why) => { if (!v) throw new Error(why); };
  const wait = async (probe, why) => {
    const end = performance.now() + 5000;
    while (!probe()) {
      check(performance.now() < end, why);
      await new Promise(resolve => setTimeout(resolve, 20));
    }
  };
  const { sheet } = await import("/ui/studio.js");
  const said = "Eva no longer has release plans, and the ones you made stay in her data folder.";
  // All that a screen reader is given, in order.
  const heard = [];
  new MutationObserver(() => {
    const now = $("#live-announcer").textContent;
    if (now) heard.push(now);
  }).observe($("#live-announcer"), { childList: true, characterData: true, subtree: true });
  for (const address of ["#/releases", "#/releases/rel_1"]) {
    location.hash = "#/settings";
    heard.length = 0;
    await wait(() => $("#settings-guide-open"), "Settings did not open");
    // A form that is open closes with the page, and must not take the sentence along.
    const form = sheet("A form").dialog;
    location.hash = address;
    await wait(() => $("#chat-input"), address + " did not open the chats");
    await wait(() => $("#studio-flash"), address + " did not say why");
    check($("#studio-flash").textContent === said, $("#studio-flash").textContent);
    // Other news may follow, but the name of the page comes before the sentence and not again.
    await wait(() => heard.includes(said), "a screen reader never hears why");
    await new Promise(resolve => setTimeout(resolve, 500));
    check(heard.lastIndexOf("Chat") < heard.indexOf(said), "a screen reader hears: " + heard.join(" | "));
    check(!form.isConnected && $("#studio-flash").parentElement === document.body, "the sentence went with the form");
    check(location.hash === "#/chat/eva/th-main", "the old address stayed: " + location.hash);
    check(document.body.dataset.page === "chat" && !$("#rail-nav [aria-current='page']"), "Chat is not the page shown");
    $("#studio-flash").remove();
  }
  check(!document.querySelector('a[href^="#/releases"]'), "a link still leads to release plans");
  return "ok";
})()
