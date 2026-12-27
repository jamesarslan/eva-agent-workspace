// A conversation opens at its newest message. Later updates leave a reader who scrolled back alone.
(async () => {
  const original = window.fetch;
  const $ = selector => document.querySelector(selector);
  const check = (ok, why) => { if (!ok) throw new Error(innerWidth + "px: " + why); };
  const wait = async (probe, why, ms = 5500) => {
    const end = performance.now() + ms;
    while (!probe()) {
      check(performance.now() < end, why);
      await new Promise(resolve => setTimeout(resolve, 20));
    }
  };
  const rows = [];
  for (let i = 1; i <= 40; i++) rows.push({ id: i, dot_id: "eva", sender: i % 2 ? "user" : "assistant",
    turn_outcome: i % 2 ? "done" : undefined, content: "Message number " + i, created_at: new Date().toISOString() });
  // The last answer ends with a card that reads something first and then grows.
  let slow = 0;
  const server = { service: "demo-notes", label: "Demo notes", transport: "stdio", runs: "npx demo-notes", known: false, summary: "",
    fields: [], settings: [], notes: Array.from({ length: 9 }, (_, i) => "Note " + i), connected: [] };
  window.fetch = async (url, opts = {}) => {
    const at = new URL(url, location.href);
    if (slow && at.pathname === "/api/local/plugins/understand") {
      await new Promise(resolve => setTimeout(resolve, slow));
      return Response.json({ servers: [server], problems: [] });
    }
    if (at.pathname === "/api/dots/eva/messages" && at.searchParams.get("thread_id") === "th-main")
      return Response.json({ dot_id: "eva", thread_id: "th-main", messages: rows });
    return original.call(window, url, opts);
  };
  const view = () => $("#view-host");
  const left = () => view().scrollHeight - view().clientHeight - view().scrollTop;
  const shown = () => ($(".chat-thread")?.innerText || "").includes("Message number 40");
  try {
    for (const visit of ["first", "second"]) {
      location.hash = "#/";
      await wait(shown, "the chat did not open");
      check(view().scrollHeight > view().clientHeight * 1.5, "the example is too short to scroll");
      await wait(() => left() < 52, "the " + visit + " visit does not start at the newest message");
      check($("#chat-jump-latest")?.hidden !== false, "Latest is offered at the end");
      view().scrollTop = 0;
      const input = $("#chat-input");
      input.value = "A draft";
      input.dispatchEvent(new Event("input", { bubbles: true }));
      $("#refresh-btn, #topbar-refresh, [aria-label='Refresh']")?.click();
      await new Promise(resolve => setTimeout(resolve, 600));
      check(shown() && view().scrollTop < 52, "a refresh moved a reader who scrolled back");
      location.hash = "#/settings";
      await wait(() => $("#settings-guide-open"), "leave chat");
    }
    // The end is where the card ends, also when it fills itself later.
    slow = 700;
    rows.push({ id: 41, dot_id: "eva", sender: "assistant", content: "Message number 41", created_at: new Date().toISOString(),
      notices: [{ kind: "connect_app", text: "", connect: "demo notes" }] });
    location.hash = "#/";
    await wait(() => $(".connect-box"), "the card at the end");
    check(!$(".connect-card"), "the example fills too early");
    await wait(() => $(".connect-card")?.textContent.includes("Note 8"), "the filled card");
    await wait(() => left() < 52, "the chat no longer shows its end after the card grew", 900);
    check($(".connect-card").getBoundingClientRect().bottom <= innerHeight, "the card is cut off");
    return "ok";
  } finally {
    window.fetch = original;
  }
})()
