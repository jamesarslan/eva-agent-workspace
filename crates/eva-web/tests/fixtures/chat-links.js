(async () => {
  const q = s => document.querySelector(s), wait = boxKit.until;
  const check = (v, why) => { if (!v) throw new Error(why + " at " + location.hash); };
  const main = "#/chat/eva/th-main", morning = "#/chat/eva/th-morning";
  const showing = hash => location.hash === hash && q("#chat-link-btn") &&
    q("#chat-input") && localStorage.getItem("eva.chat.thread") === hash.split("/").at(-1);
  const put = (field, text) => {
    field.value = text;
    field.dispatchEvent(new Event("input", { bubbles: true }));
  };
  const copied = [];
  Object.defineProperty(navigator, "clipboard", { configurable: true, value: {
    writeText: async text => { copied.push(text); },
  } });
  const copy = async (how, id) => {
    const link = q("#chat-link-btn"), rect = link.getBoundingClientRect();
    check(rect.width > 0 && rect.left >= 0 && rect.right <= innerWidth, "hidden address button");
    link.click();
    const detail = q(".menu .menu-detail");
    check(detail?.textContent === "Session ID " + id && detail.scrollWidth <= detail.clientWidth, "session ID not readable");
    const n = copied.length;
    [...document.querySelectorAll(".menu-item")].find(b => b.textContent.trim() === how).click();
    await wait(() => copied.length === n + 1, "clipboard");
    return copied.at(-1);
  };
  await wait(() => showing(main), "initial conversation address");
  check(await copy("Copy link", "th-main") === location.origin + location.pathname + main, "query or text in link");
  check(await copy("Copy ID", "th-main") === "th-main", "wrong ID");
  const initial = history.length;
  put(q("#chat-input"), "Keep this only in General.");
  q("#cmd-palette-btn").click();
  await wait(() => q("#cmd-palette").open, "search");
  put(q("#cmd-palette-input"), "th-morning");
  await wait(() => q("#cmd-opt-chat-chat-eva-th-morning"), "exact ID search");
  q("#cmd-opt-chat-chat-eva-th-morning").click();
  await wait(() => showing(morning) && q('[data-message-id="2"]'), "found chat");
  check(!q("#chat-input").value && history.length === initial + 1, "duplicated entry or wrong draft");
  check(await copy("Copy ID", "th-morning") === "th-morning", "stale ID");
  history.back();
  await wait(() => showing(main) && q("#chat-input").value === "Keep this only in General.", "Back to the draft");
  history.forward();
  await wait(() => showing(morning) && !q("#chat-input").value, "Forward to Morning");
  q("#nav-new").click();
  await wait(() => location.hash === "#/" && !q("#chat-link-btn") && q("#chat-input"), "new chat without an ID");
  put(q("#chat-input"), "A separate draft.");
  check(!JSON.stringify(history.state).includes("draft."), "draft in history");
  history.back();
  await wait(() => showing(morning) && !q("#chat-input").value, "Back from the draft");
  history.forward();
  await wait(() => location.hash === "#/" && q("#chat-input")?.value === "A separate draft.", "draft restored");

  // A slow lookup for a link outside the history page must never reopen that chat.
  const real = window.fetch;
  let release, blocked, looked;
  window.fetch = async (url, opts) => {
    const u = new URL(url.url || url, location.href);
    if (u.pathname === "/api/references" && u.searchParams.get("q") === "th-slow") {
      await new Promise(resolve => { release = resolve; });
      looked = true;
      return Response.json({ chats: [{ agent: "eva", id: "th-slow", title: "Late" }] });
    }
    if (blocked && u.pathname.endsWith("/messages") && u.searchParams.get("thread_id") === "th-main") {
      return Response.json({ error: "Access refused" }, { status: 403 });
    }
    return real(url, opts);
  };
  location.hash = "#/chat/eva/th-slow";
  await wait(() => release, "older chat lookup");
  location.hash = morning;
  await wait(() => showing(morning) && q('[data-message-id="2"]'), "newer navigation");
  release();
  await wait(() => looked, "late lookup answered");
  await new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done)));
  check(showing(morning) && q('[data-message-id="2"]'), "stale lookup replaced the chat");

  for (const bad of ["#/chat/eva/gone", "#/chat/scout/th-main", "#/chat/eva/../th-main", main]) {
    blocked = bad === main;
    location.hash = bad;
    await wait(() => q("#main-content h1")?.textContent === "Chat unavailable", "refused " + bad);
    check(location.hash === bad && !q("#chat-input") && !q(".chat-msg") && !q("#chat-link-btn"), "wrong chat on failure");
    check(localStorage.getItem("eva.chat.thread") === "th-morning", "failure overwrote selection");
    if (!blocked) {
      history.back();
      await wait(() => showing(morning) && q('[data-message-id="2"]'), "return from invalid link");
    }
  }
  blocked = false;
  [...document.querySelectorAll("#main-content button")].find(b => b.textContent === "Try again").click();
  await wait(() => showing(main) && q("#chat-input").value === "Keep this only in General.", "retry with original draft");
  window.fetch = real;
  return "ok";
})()
