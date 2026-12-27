// "Work freely" between two computers: the switch for this one and the switch on the card of the
// other one. The other Eva is made up. The preview keeps the choices.
(async () => {
  const $ = (sel, root = document) => root.querySelector(sel);
  const check = (v, why) => { if (!v) throw new Error(why); };
  const wait = async (probe, why) => {
    const end = performance.now() + 5000;
    while (!probe()) {
      if (performance.now() > end) throw new Error(why + ". The page says: " + $("#main-content").innerText.slice(0, 600));
      await new Promise(resolve => requestAnimationFrame(resolve));
    }
    return probe();
  };
  const top = () => [...document.querySelectorAll("dialog[open]")].pop();
  const press = (text) => {
    const button = [...top().querySelectorAll("button")].find(b => b.textContent.trim() === text);
    check(button, "no button " + text);
    button.click();
  };
  const here = () => $(".free-work-here"), card = () => $(".machine-grid .machine-card");
  const lever = (root) => $('input[role="switch"]', root);
  const fit = why => check(document.documentElement.scrollWidth <= innerWidth + 1, why + " is wider than the screen");

  const overview = { format: "eva-overview-2", version: "0.24.1", web_address: null, made_at: "2026-12-04T06:00:00Z", needs_you: 0, agents: [], routines: [],
    sessions: [], left_out: { agents: 0, routines: 0, sessions: 0, others: 0 }, can: [], level: "balanced", free_work: false, tools: [], others: [] };
  let eva = { name: "gpu-box", answered_at: "2026-12-04T06:00:00Z", problem: null, chat_command: null, overview };
  const machine = { name: "gpu-box", target: "demo@192.0.2.10", system: "Fedora Linux 43", os: "posix", require_pq_kex: false, pair_command: "",
    last_check: { checked_at: "2026-12-04T06:00:00Z", reachable: true, kex_algorithm: "mlkem768x25519-sha256", pq_kex: true } };
  const sent = [], asked = [], original = window.fetch;
  const { ask, forgetEva } = await import("/ui/other-evas.js");
  let instead = null, hold = null;
  window.fetch = async (input, opts = {}) => {
    const { pathname, search, origin } = new URL(input, location.href), method = opts.method || "GET";
    if (origin !== location.origin) throw new Error("external request");
    if (pathname === "/api/local/machines") return Response.json({ checked_at: "2026-12-04T06:00:00Z", machines: [machine], add_command: "" });
    if (pathname === "/api/local/other-evas") return Response.json({ computers: [eva], ask_again_seconds: 180 });
    if (pathname.startsWith("/api/local/other-evas/")) { asked.push(JSON.parse(opts.body)); return Response.json(eva); }
    if (pathname !== "/api/asking-off") return original(input, opts);
    sent.push([method, search, opts.body ? JSON.parse(opts.body) : null, new Headers(opts.headers).get("X-Eva-Agent")]);
    if (instead && method !== "GET") return Response.json({ error: "Eva could not save this choice." }, { status: 409 });
    if (method === "POST" && hold) await hold;
    const answer = await original(input, opts);
    return instead ? Response.json({ ...await answer.json(), ...instead }) : answer;
  };
  const changes = () => sent.filter(([method]) => method !== "GET");
  const refresh = async (more) => {
    eva = { ...eva, overview: { ...overview, ...more } };
    const asked = sent.length;
    // One question at a time: an earlier one may still be under way.
    await wait(() => { void ask("gpu-box"); return sent.length > asked; }, "that Eva is asked again");
    await wait(() => sent.length > asked && sent.at(-1)[1] === "?computer=gpu-box", "the choice is looked up after each answer");
  };

  try {
    // Every page listens, so this one may be waiting for news of the list from before.
    forgetEva("");
    location.hash = "#/machines";
    await wait(() => card() && lever(card()) && !here().hidden, "the two switches");
    check($(".computers").children[1] === here() && $("h2", here()).textContent === "This computer", "this computer comes first");
    check(!lever(here()).checked && !lever(card()).checked && !changes().length, "opening the page allows nothing");
    check(card().textContent.includes("Works freely") && card().textContent.includes("Eva asks before commands there. In a project she edits files alone."), "what the card says");
    check([...card().querySelectorAll("button, a")].filter(b => b.checkVisibility()).length <= 3, "a card with too many buttons");
    fit("Computers");

    // The other computer: one press, one yes. The words come from Eva, and "Keep asking" is the way out.
    lever(card()).focus();
    lever(card()).click();
    check(!lever(card()).checked && $(".dialog-title", top()).textContent === "Let Eva work freely on gpu-box?", "the question");
    const says = top().textContent;
    for (const part of ["until you turn it off", "Still ask before paying", "Still ask before deleting outside the project", "refuses to wipe a disk or a home folder",
      "It covers work that starts on this computer. gpu-box has to allow it too."]) check(says.includes(part), "the dialog does not say: " + part);
    check(!says.includes("session ends") && document.activeElement.textContent === "Keep asking", "a warning for a session, or the yes has the focus");
    fit("the question");
    press("Keep asking");
    check(!changes().length && !lever(card()).checked, "no is no");
    lever(card()).click();
    top().querySelector('[data-box="deletes"]').click();
    // News of that computer come while the yes is being saved. What was true before does not count then.
    let release;
    hold = new Promise(resolve => { release = resolve; });
    press("Work freely");
    void ask("gpu-box");
    await wait(() => asked.length === 1, "the news");
    await new Promise(resolve => setTimeout(resolve, 100));
    asked.length = 0;
    hold = null;
    release();
    await wait(() => lever(card()).checked, "it is on");
    check(JSON.stringify(changes()) === JSON.stringify([["POST", "", { computer: "gpu-box", in_my_name: false, deletes: true, understood: true }, "active"]]), "what was sent: " + JSON.stringify(changes()));
    check(document.activeElement === lever(card()), "the focus was lost");
    check(card().textContent.includes("Not yet: turn on “Let my other Evas work freely here” on gpu-box."), "what is still missing");
    check(!lever(here()).checked, "work that arrives here is another yes");
    await wait(() => asked.length === 1 && asked[0].soft === false, "that Eva is asked whether it is allowed there by now");
    await new Promise(resolve => setTimeout(resolve, 50));
    document.dispatchEvent(new Event("visibilitychange"));
    await wait(() => asked.length === 2 && asked[1].soft === false, "and when the owner comes back to the page");

    await refresh({ level: "safe" });
    await wait(() => card().textContent.includes("Not yet: gpu-box is at the Safe level"), "the level over there");
    await refresh({ free_work: true });
    await wait(() => card().textContent.includes("Still asks before deleting outside the project.") && !card().textContent.includes("Not yet"), "both agree");

    // This computer.
    lever(here()).focus();
    lever(here()).click();
    check($(".dialog-title", top()).textContent === "Let my other Evas work freely here?" && top().textContent.includes("Your other Evas then run commands"), "the question for this computer");
    fit("the question for this computer");
    press("Work freely");
    await wait(() => lever(here()).checked, "this computer is on");
    check(here().textContent.includes("Only wiping and Eva's own settings still stop."), "what still stops here");
    check(document.activeElement === lever(here()), "the focus was lost on this computer");

    // Off is one press without a question.
    lever(here()).click();
    lever(card()).click();
    check(!top(), "turning it off asks nothing");
    await wait(() => !lever(here()).checked && !lever(card()).checked, "both are off");
    check(changes().at(-1)[0] === "DELETE" && changes().slice(-2).map(c => c[1]).sort().join() === "?computer=gpu-box,?other_evas=true", "what was turned off");

    // A choice that could not be saved moves no switch and says why.
    instead = {};
    lever(here()).click();
    press("Work freely");
    await wait(() => here().textContent.includes("Eva could not save this choice."), "the reason");
    check(!lever(here()).checked, "a switch that lies");

    // On a phone the yes is not on offer. The reason stands once, and off still works.
    instead = { offered: false, reason: "You can turn this on only at the computer that runs this Eva." };
    location.hash = "#/settings";
    await wait(() => !$(".machine-grid"), "another page");
    const now = Date.now;
    Date.now = () => now() + 60000;
    location.hash = "#/machines";
    await wait(() => card() && lever(here())?.disabled, "the switch for this computer waits");
    check(!here().textContent.includes("could not save"), "an old problem is gone");
    await refresh({});
    await wait(() => !lever(card()), "a card without an offer");
    check($("#main-content").textContent.split("You can turn this on only").length === 2, "the reason stands once");
    instead.note = "gpu-box did not answer. Agents that Eva started there go on without asking until she reaches it.";
    await refresh({});
    await wait(() => card().textContent.includes(instead.note) && !lever(card()).checked, "that gpu-box does not know yet that it is off");
    delete instead.note;
    instead.asking_off = true;
    await refresh({ free_work: true });
    await wait(() => lever(card())?.checked && !lever(card()).disabled, "what is on can be turned off from everywhere");
    Date.now = now;
    fit("the end");
    return "ok";
  } catch (error) { return error.stack || String(error); }
  finally { window.fetch = original; }
})()
