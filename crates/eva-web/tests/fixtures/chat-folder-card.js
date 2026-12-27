// A reply can offer to work in a folder. Nothing starts until the person presses Start, the choice
// that allows everything shows its warning first, and the card then follows the session.
(async () => {
  const $ = sel => document.querySelector(sel);
  const check = (v, why) => { if (!v) throw new Error(why); };
  const wait = async (probe, why) => {
    const end = performance.now() + 8000;
    while (!probe()) {
      check(performance.now() < end, why);
      await new Promise(resolve => setTimeout(resolve, 20));
    }
  };
  const original = window.fetch;
  const notice = "Use the card under this reply to start. Nothing has started yet.";
  const everything = { offered:true, reason:null, warning:"It can delete things.", never:"Eva never wipes a disk.",
    boxes:[{ id:"in_my_name", label:"Ask before paying", ticked:true }, { id:"deletes", label:"Ask before deleting", ticked:true }] };
  const card = { id:"fc_1", state:"open", folder:"~/video-lab", name:"video-lab", exists:false, holds:"", task:"Research captions",
    model:{ account:"", model:"", effort:"xhigh", name:"Demo Large", level:"Extra high" }, access:"Smart", full_access:false, everything, note:"", session:null };
  const calls = [], saved = [];
  let refuse = true;
  window.fetch = async (url, opts = {}) => {
    const target = new URL(url, location.href), body = opts.body ? JSON.parse(opts.body) : null;
    check(target.origin === location.origin, "external contact");
    if (target.pathname === "/api/open-folder/fc_1") {
      check(new Headers(opts.headers).get("X-Eva-Agent") === "active", "the card does not say where it is pressed");
      if (!body) return Response.json(card);
      calls.push(body);
      if (refuse) {
        refuse = false;
        Object.assign(card, { exists:true, holds:"1 video, 35 MB" });
        return Response.json({ error:"The folder changed since this card was made.", code:"folder_changed" }, { status:409 });
      }
      Object.assign(card, { state:"started", session:{ id:"ws_demo", state:"working", text:"" } });
      return Response.json(card);
    }
    if (/\/chat(\/routed)?\/stream$/.test(target.pathname)) {
      const id = 920001 + saved.length;
      const reply = { id, sender:"assistant", model_used:"demo", content:"I prepared it below.", notices:[{ kind:"open_folder:fc_1", text:notice }] };
      saved.push({ id:id - 1, sender:"user", content:body.message, turn_outcome:"done" }, reply);
      return new Response("event: reply\ndata: " + JSON.stringify({ reply }) + "\n\n", { headers:{ "content-type":"text/event-stream" } });
    }
    if (saved.length && /\/messages$/.test(target.pathname)) return Response.json({ messages:saved });
    return original(url, opts);
  };
  try {
    location.hash = "#/";
    const box = () => $(".folder-card");
    const button = name => [...box().querySelectorAll("button, a")].find(b => b.textContent === name);
    await wait(() => $('.chat-thread-item[aria-current="true"]') && $("#chat-input"), "a saved conversation");
    $("#chat-input").value = "Make a folder video-lab and work in it";
    $("#chat-input").dispatchEvent(new Event("input", { bubbles:true }));
    await wait(() => $("#chat-send-btn:enabled"), "composer");
    $("#chat-send-btn").click();
    await wait(() => box()?.innerText.includes("Not started yet"), "folder card");
    for (const part of ["~/video-lab", "Eva will create it.", "Demo Large", "Extra high", "Smart", "Allow everything for this session"]) {
      check(box().innerText.includes(part), "card leaves out: " + part + "\n" + box().innerText);
    }
    check(!$('.chat-msg-notice[data-notice-kind^="open_folder"]'), "the notice repeats the card");
    check(!calls.length, "something started without a click");
    check(button("Start") && !box().innerText.includes(everything.warning), "everything was allowed without being asked for");
    check(box().scrollWidth <= box().clientWidth + 1, "card overflows");

    const task = box().querySelector("textarea");
    task.value = "Research captions and fonts";
    task.dispatchEvent(new Event("input", { bubbles:true }));
    box().querySelectorAll('input[type="radio"]')[1].click();
    check(box().innerText.includes(everything.warning) && box().innerText.includes(everything.never), "no warning");
    box().querySelector('input[data-box="in_my_name"]').click();
    // Another page and back must not lose the edit.
    location.hash = "#/settings";
    await wait(() => !box(), "left Chat");
    location.hash = "#/";
    await wait(() => box()?.querySelector("textarea")?.value === "Research captions and fonts", "the edit after coming back");

    // The folder appeared in the meantime. The card shows it, and the person presses again.
    button("Start with everything allowed").click();
    await wait(() => box().innerText.includes("1 video, 35 MB"), "the folder as it is now");
    check(box().innerText.includes("The folder changed") && button("Start with everything allowed"), "the reason and the choice");
    button("Start with everything allowed").click();
    await wait(() => location.hash === "#/work/s/ws_demo", "the session");
    check(calls.length === 2 && calls[1].op === "start" && calls[1].everything.in_my_name === true && calls[1].everything.deletes === false && calls[1].task === "Research captions and fonts" && !calls[1].model,
      "wrong start: " + JSON.stringify(calls));

    location.hash = "#/";
    await wait(() => box()?.innerText.includes("Working"), "the session's state in the card");
    check(!button("Start") && button("Open session"), "a started card offers to start again");
    card.session = { id:"ws_demo", state:"needs_you", text:"" };
    await wait(() => button("Answer in the session"), "a question in the session");
    let news = 0;
    window.addEventListener("eva:chat-result", () => news++, { once:true });
    card.session = { id:"ws_demo", state:"finished", text:"I wrote **research.md**." };
    await wait(() => box().innerText.includes("Finished") && box().querySelector(".folder-result strong"), "the result");
    check(news === 1, "Chat did not hear of the result");
    // The person writes again in the session. The card shows it after coming back to Chat.
    location.hash = "#/settings";
    await wait(() => !box(), "left Chat again");
    card.session = { id:"ws_demo", state:"needs_you", text:"" };
    location.hash = "#/";
    await wait(() => box() && button("Answer in the session"), "the card is as old as the last visit");
    return "ok";
  } finally {
    window.fetch = original;
  }
})()
