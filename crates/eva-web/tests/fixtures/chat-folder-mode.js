// A folder card shows the chat's mode when open, and follows a session that already started.
(async () => {
  const q = sel => document.querySelector(sel);
  const check = (ok, why) => { if (!ok) throw new Error(why); };
  const wait = async (probe, why) => {
    const until = performance.now() + 8000;
    while (!probe()) {
      check(performance.now() < until, why);
      await new Promise(resolve => setTimeout(resolve, 20));
    }
    return probe();
  };
  const prior = window.fetch;
  const everything = { offered: true, reason: null, warning: "It can delete things.", never: "Eva never wipes a disk.",
    boxes: [{ id: "in_my_name", label: "Ask before paying", ticked: true }, { id: "deletes", label: "Ask before deleting", ticked: true }] };
  const openCard = { id: "fc_edits", state: "open", folder: "~/papers", name: "papers", exists: true, holds: "3 documents",
    task: "Read the papers", model: { account: "", model: "", effort: "", name: "Demo Large", level: "" },
    access: "Accept edits", full_access: false, everything, note: "", session: null };
  const startedCard = { id: "fc_auto", state: "started", folder: "~/papers", name: "papers", exists: true, holds: "",
    task: "Summarize the papers", model: { account: "", model: "", effort: "", name: "Demo Large", level: "" },
    access: "Smart", full_access: true, everything, note: "", session: { id: "ws_auto", state: "working", text: "" } };
  const saved = [];
  let turn = 0;
  window.fetch = async (url, opts = {}) => {
    const target = new URL(url, location.href), body = opts.body && typeof opts.body === "string" ? JSON.parse(opts.body) : null;
    check(target.origin === location.origin, "external request");
    if (target.pathname === "/api/open-folder/fc_edits") return Response.json(openCard);
    if (target.pathname === "/api/open-folder/fc_auto") return Response.json(startedCard);
    if (/\/chat(\/routed)?\/stream$/.test(target.pathname)) {
      turn += 1;
      const id = 930000 + turn * 2;
      const notice = turn === 1
        ? { kind: "open_folder:fc_edits", text: "Press Start." }
        : { kind: "open_folder:fc_auto", text: "Started a Work session in papers." };
      const reply = { id, sender: "assistant", model_used: "demo", content: turn === 1 ? "Ready below." : "Started below.", notices: [notice] };
      saved.push({ id: id - 1, sender: "user", content: body.message, turn_outcome: "done" }, reply);
      return new Response("event: reply\ndata: " + JSON.stringify({ reply }) + "\n\n", { headers: { "content-type": "text/event-stream" } });
    }
    if (saved.length && /\/messages$/.test(target.pathname)) return Response.json({ messages: saved });
    return prior(url, opts);
  };
  const send = async (text) => {
    q("#chat-input").value = text;
    q("#chat-input").dispatchEvent(new Event("input", { bubbles: true }));
    (await wait(() => q("#chat-send-btn:enabled"), "Send")).click();
  };
  try {
    location.hash = "#/";
    await wait(() => q('.chat-thread-item[aria-current="true"]') && q("#chat-input"), "Chat");
    await send("Work in papers");
    const first = await wait(() => {
      const box = q(".folder-card");
      return box?.innerText.includes("Not started yet") ? box : null;
    }, "open folder card");
    check(first.innerText.includes("Accept edits") && first.innerText.includes("Edits files in the project and tests alone"),
      "card did not show Accept edits: " + first.innerText);

    await send("Work in papers with allow everything");
    const second = await wait(() => {
      const boxes = [...document.querySelectorAll(".folder-card")];
      return boxes.length === 2 && boxes[1].innerText.includes("Working") ? boxes[1] : null;
    }, "auto-started folder card");
    check(!second.innerText.includes("Not started yet") && second.innerText.includes("Open session"),
      "auto-started card wrong: " + second.innerText);
    return "ok";
  } finally {
    window.fetch = prior;
  }
})()
