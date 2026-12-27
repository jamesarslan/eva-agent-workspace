// A message is sent once, also when the person leaves the session before the answer arrives.
(async () => {
  const $ = (sel) => document.querySelector(sel);
  const check = (v, why) => { if (!v) throw new Error(why); };
  const wait = async (probe, why) => {
    const end = performance.now() + 6000;
    while (!probe()) {
      if (performance.now() > end) throw new Error("timed out: " + why);
      await new Promise(resolve => setTimeout(resolve, 16));
    }
    return probe();
  };
  const button = (text) => [...document.querySelectorAll("button")].find(b => b.textContent.trim() === text);
  const input = () => $("#work-composer-input");
  const kept = () => Object.keys(sessionStorage).filter(k => sessionStorage[k] === "Update the notes");
  const type = (text) => {
    input().value = text;
    input().dispatchEvent(new Event("input", { bubbles: true }));
  };
  const send = () => input().dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
  const original = window.fetch;
  const inputPath = "/api/local/work-sessions/ws_work1/input";
  let answer = null;
  let sent = 0;
  window.fetch = async (url, opts = {}) => {
    const { pathname, origin } = new URL(url, location.href);
    if (origin !== location.origin) throw new Error("external request");
    if (pathname !== inputPath) return original(url, opts);
    sent++;
    const response = await original(url, opts);
    await new Promise(resolve => { answer = resolve; });
    answer = null;
    return response;
  };
  const session = async () => {
    location.hash = "#/work/s/ws_work1";
    await wait(() => input() && !input().disabled && $("[data-work-now]")?.innerText.includes("Working"), "running session");
  };
  try {
    // Left for the list, and back after the answer.
    await session();
    type("Update the notes");
    check(kept().length === 1, "the unsent text is not kept");
    send();
    await wait(() => answer, "first message on its way");
    location.hash = "#/work";
    await wait(() => !input(), "the list");
    answer();
    await wait(() => !kept().length, "the text to be forgotten after the answer");
    await session();
    check(!input().value, "a message that was sent is offered again: " + input().value);

    // Back before the answer.
    type("Update the notes");
    send();
    await wait(() => answer, "second message on its way");
    location.hash = "#/work";
    await wait(() => !input(), "the list again");
    await session();
    answer();
    await wait(() => !input().value && !kept().length, "the open message box to be emptied");
    check(sent === 2, "sent " + sent + " times");

    // Something else was typed meanwhile. It stays.
    type("Update the notes");
    send();
    await wait(() => answer, "third message on its way");
    location.hash = "#/work";
    await wait(() => !input(), "the list once more");
    await session();
    type("Then run the tests");
    answer();
    await new Promise(resolve => setTimeout(resolve, 100));
    check(input().value === "Then run the tests", "new words were wiped");

    // Held messages change while a message is refused. They can still be sent.
    type("");
    $("[data-composer-stop]").click();
    await wait(() => button("Send now") && !button("Send now").disabled, "held messages");
    const waiting = document.querySelectorAll(".work-queue-chip").length;
    window.fetch = async (url, opts = {}) => {
      if (new URL(url, location.href).pathname !== inputPath) return original(url, opts);
      await new Promise(resolve => { answer = resolve; });
      return Response.json({ error: "Not now." }, { status: 409 });
    };
    type("One more");
    send();
    await wait(() => answer, "a message that will be refused");
    document.querySelector("[data-queue-remove]").click();
    await wait(() => document.querySelectorAll(".work-queue-chip").length === waiting - 1, "one message less");
    check(button("Send now")?.disabled, "Send now while another message is on its way");
    answer();
    await wait(() => $("[data-work-composer]").innerText.includes("Not now."), "the refusal");
    check(!button("Send now").disabled, "Send now stayed off after the refusal");

    // Eva restarted while messages waited. They show on hold, and one click goes on from there.
    let onHold = [{ id: "qm1", mode: "queue", message: "Add a test", created_at: "2026-12-03T09:00:00Z", held: true }];
    window.fetch = async (url, opts = {}) => {
      const { pathname } = new URL(url, location.href);
      if (pathname === "/api/local/work-sessions/ws_int1/queue/qm1/send") {
        onHold = [];
        const resumed = await (await original("/api/local/work-sessions/ws_int1/resume", { ...opts, body: "{}" })).json();
        return Response.json({ ok: true, session: resumed.session, queue: [] });
      }
      const response = await original(url, opts);
      if (pathname !== "/api/local/work-sessions/ws_int1" || !onHold.length) return response;
      return Response.json({ ...await response.json(), queue: onHold });
    };
    location.hash = "#/work/s/ws_int1";
    await wait(() => $('.work-queue-chip[data-queue-held="true"]')?.textContent.includes("Add a test"), "the message that waited");
    check($(".work-queue-held").textContent === "1 message waits. It goes first when you send another.",
      "wording: " + $(".work-queue-held").textContent);
    button("Send now").click();
    await wait(() => !$(".work-queue-chip") && $("[data-work-now]").innerText.includes("Ready"), "the session to go on");
    await wait(() => $('.work-stage[data-tone="live"]'), "the page to follow the resumed session: " + $(".work-stage")?.textContent);
    check(document.documentElement.scrollWidth <= innerWidth + 1, "waiting messages overflow");
    return "ok";
  } finally { window.fetch = original; }
})()
