// The name of another computer in a message: a chip that can be taken away, one that is only
// offered, and the link that is sent. The computers and the answers are made up.
(async () => {
  const $ = (sel, root = document) => root.querySelector(sel);
  const check = (v, why) => { if (!v) throw new Error(why); };
  const wait = async (probe, why) => {
    const end = performance.now() + 6000;
    while (!probe()) {
      if (performance.now() > end) throw new Error("waiting for " + why);
      await new Promise(resolve => requestAnimationFrame(resolve));
    }
    return probe();
  };
  const eva = (name, mention, more) => ({ name, id: name, mention, nicknames: [], address: name, system: null, answered_at: new Date().toISOString(), problem: null, chats: { needs_you: 0, rows: [] },
    overview: { agents: [], routines: [], sessions: [], others: [], left_out: {}, can: ["chat"] }, ...more });
  const computers = [eva("gpu-box", "a1", { nicknames: ["big one"] }), eva("studio", "b2", { problem: { code: "not_reachable", text: "studio did not answer." } })];
  const asked = [], sent = [], puts = [], original = window.fetch;
  let always = false;
  // What the daemon does, as far as this page needs it. Its own tests prove the rules.
  const find = ({ text, without, pasted }) => {
    const marks = [], link = [];
    for (const [word, name, id] of [["big one", "gpu-box", "a1"], ["gpu-box", "gpu-box", "a1"], ["studio", "studio", "b2"]]) {
      const at = text.indexOf(word), named = text[at - 1] === "@";
      if (at < 0 || without.includes(word) || pasted.some(([from, to]) => at >= from && at < to)) continue;
      const sure = word !== "studio" || named || always;
      marks.push({ at, word, name, id, sure, reach: "work" });
      if (sure) link.push([(named ? "@" : "") + word, "[" + word + "](#/machines?id=" + id + ")"]);
    }
    return { marks, linked: link.reduce((out, [from, to]) => out.replace(from, to), text) };
  };
  window.fetch = async (input, opts = {}) => {
    const { pathname } = new URL(input, location.href), body = typeof opts.body === "string" ? JSON.parse(opts.body) : null;
    if (pathname === "/api/local/other-evas") return Response.json({ computers, ask_again_seconds: 180 });
    if (pathname === "/api/local/hub/names") { asked.push(body); return Response.json(find(body)); }
    if (pathname.endsWith("/names")) { puts.push([pathname, body]); always = true; return Response.json({ nicknames: [] }); }
    if (pathname.endsWith("/chat/routed/stream")) sent.push(body.message);
    return original(input, opts);
  };
  const box = () => $("#chat-input"), row = () => $(".chat-view .ref-row");
  const words = () => [...row().querySelectorAll(".ref-chip")].map(chip => chip.innerText.replace(/\s+/g, " ").trim()).join(" | ");
  const write = text => { box().focus(); box().value = text; box().setSelectionRange(text.length, text.length); box().dispatchEvent(new Event("input", { bubbles: true })); };
  const chip = text => [...row().querySelectorAll(".ref-chip")].find(one => one.textContent.includes(text));
  try {
    // Every page listens, so this one may be waiting for news of the list from before.
    (await import("/ui/other-evas.js")).forgetEva("");
    location.hash = "#/";
    await wait(() => box() && $(".hub-group"), "the chat and the computers");

    // Without a name nobody is asked.
    write("Write a poem about boxes");
    await new Promise(resolve => setTimeout(resolve, 300));
    check(!asked.length && !row().checkVisibility(), "a message without a name");

    // A sure name has a chip. A plain word is offered and counts after a press.
    write("Copy it from the big one to the studio");
    await wait(() => row().querySelectorAll(".ref-chip").length === 2, "two chips");
    check(words() === "gpu-box × | studio? Always", "the chips: " + words());
    check(document.documentElement.scrollWidth <= innerWidth + 1, "wider than the screen");
    chip("studio?").querySelector("button").click();
    await wait(() => chip("studio")?.querySelector(".ref-remove"), "the offer is taken");
    check(box().value === "Copy it from the big one to the @studio" && document.activeElement === box(), "the text: " + box().value);
    check(chip("studio").textContent.includes("away"), "a computer that is away says so before sending: " + words());

    // The cross takes a mark away and leaves the words.
    chip("studio").querySelector(".ref-remove").click();
    await wait(() => row().querySelectorAll(".ref-chip").length === 1, "the mark is gone");
    check(box().value === "Copy it from the big one to the studio", "the words stay: " + box().value);

    // "Always" makes a plain word count.
    write("");
    await new Promise(resolve => setTimeout(resolve, 50));
    write("Look at the studio");
    await wait(() => chip("studio?"), "the offer again");
    [...chip("studio?").querySelectorAll("button")].find(b => b.textContent === "Always").click();
    await wait(() => chip("studio")?.querySelector(".ref-remove"), "it counts");
    check(JSON.stringify(puts) === '[["/api/local/other-evas/studio/names",{"always":"studio"}]]', "what is kept: " + JSON.stringify(puts));
    always = false;

    // Pasted text is told with its place, and a name in it has no mark.
    write("");
    await new Promise(resolve => setTimeout(resolve, 50));
    const data = new DataTransfer();
    data.setData("text/plain", "error on gpu-box");
    box().dispatchEvent(new ClipboardEvent("paste", { clipboardData: data, bubbles: true, cancelable: true }));
    write("\u{1F380} error on gpu-box");
    await wait(() => asked.at(-1)?.text.startsWith("\u{1F380}"), "the pasted text is looked at");
    check(JSON.stringify(asked.at(-1).pasted) === "[[3,19]]" && !row().checkVisibility(), "its place: " + JSON.stringify(asked.at(-1).pasted));

    // "@" offers computers, also by a nickname.
    write("");
    await new Promise(resolve => setTimeout(resolve, 50));
    write("On @big");
    const offer = await wait(() => [...document.querySelectorAll("#chat-mentions .chat-command")].find(one => one.textContent.includes("gpu-box")), "the menu");
    check(offer.textContent.includes("big one"), "its nicknames: " + offer.textContent);
    offer.click();
    await wait(() => box().value.startsWith("On @gpu-box"), "it is taken");

    // What is sent has a link.
    write("What runs on gpu-box now?");
    await wait(() => chip("gpu-box"), "the chip");
    $("#chat-send-btn").click();
    await wait(() => sent.length === 1, "the message goes");
    check(sent[0] === "What runs on [gpu-box](#/machines?id=a1) now?", "what is sent: " + sent[0]);

    // A plain word that may be the name goes along as a hint. The person only sees the word.
    const { mentionNodes, refOf, withNames, withoutLinks } = await import("/ui/chat-references.js");
    const hint = "Paint the [studio](#/machines?id=b2&maybe=1) and look at [gpu-box](#/machines?id=a1)";
    check(withoutLinks(hint) === "Paint the studio and look at gpu-box" && withNames(hint) === "Paint the studio and look at @gpu-box", "as text: " + withNames(hint));
    check(mentionNodes(hint).map(one => one.nodeType ? "<" + one.textContent.trim() + ">" : one).join("") === "Paint the studio and look at <gpu-box>", "no chip for a word");
    check(refOf("#/machines?id=b2&maybe=1").id === "b2", "it is still this computer");
    return "ok";
  } catch (error) {
    return String(error.stack || error);
  } finally {
    window.fetch = original;
  }
})()
