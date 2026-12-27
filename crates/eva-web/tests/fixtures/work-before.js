// A session that began in its own program: its earlier turns stand above the new messages, once asked for.
(async () => {
  const $ = (selector) => document.querySelector(selector), all = (selector) => [...document.querySelectorAll(selector)];
  const check = (ok, why) => { if (!ok) throw new Error(innerWidth + "px: " + why); };
  const wait = (probe, why) => boxKit.until(probe, innerWidth + "px: " + why);
  const real = window.fetch, row = "a".repeat(64), asked = [];
  const turns = Array.from({ length: 60 }, (_, i) => ({ speaker: i % 2 ? "assistant" : "user", text: (i % 2 ? "Answer **" : "Question ") + i + (i % 2 ? "**" : ""), timestamp: "" }));
  // Steps have only their names there. Many of them in a row are one line.
  turns[3].text = "[tool: Bash]"; turns[4] = { speaker: "assistant", text: "Looked.\n[tool: Read]\n[tool: Edit]", timestamp: "" }; turns[5].text = "[tool: Bash]";
  turns[6] = { speaker: "system", text: "Rules of the program", timestamp: "" };
  // The program wrote the new messages into its own file too. They must not come twice.
  const file = [...turns, { speaker: "user", text: "Which number?", timestamp: "" }, { speaker: "assistant", text: "47", timestamp: "" }];
  const events = (before) => [
    { seq: 1, kind: "status", payload: { state: "starting", text: "Starting", ...(before && { before }) } },
    { seq: 2, kind: "user_message", payload: { message: "Which number?" } },
    { seq: 3, kind: "assistant_text", payload: { text: "47" } },
  ];
  let gone = false;
  window.fetch = async (input, init = {}) => {
    const url = new URL(input?.url || input, location.href), id = url.pathname.split("/").pop();
    if (url.pathname === "/api/local/sessions/" + row) {
      asked.push(url.search);
      if (gone) return Response.json({ error: "No coding session with this id." }, { status: 404 });
      const end = Number(url.searchParams.get("before")), first = Math.max(0, end - Number(url.searchParams.get("limit")));
      return Response.json({ id: row, first, total_turns: file.length, turns: file.slice(first, end) });
    }
    if (url.pathname.startsWith("/api/local/work-sessions/ws_before_")) {
      return Response.json({ session: { id, title: id, harness: "claude", status: "ended", live: false, trust_mode: "strict", project_name: "demo-repo" },
        events: events(id === "ws_before_none" ? null : { id: row, turns: 60 }), events_first_seq: 1, events_last_seq: 3, events_has_more_before: false });
    }
    return real(input, init);
  };
  const button = () => $("[data-work-show-earlier]");
  const said = () => all("[data-work-timeline] [data-event-kind]").map((node) => node.textContent.trim());
  const open = async (id) => {
    location.hash = "#/work/s/" + id;
    // The page before it has the same answer, so its own title says which one is there.
    await wait(() => $(".work-session-title")?.title === id && said().includes("47"), id + " opens");
  };
  try {
    await open("ws_before_some");
    check(said().length === 2 && !asked.length, "only the new messages, and nothing is read before somebody asks: " + said());
    check(button().textContent === "Show earlier", "one button: " + button()?.textContent);
    button().click();
    await wait(() => said().length === 52, "50 earlier turns");
    check(said()[0] === "Question 10" && said()[49] === "Answer 59" && said()[50] === "Which number?", "in their order: " + said().slice(0, 2));
    check($("[data-work-timeline] strong")?.textContent === "11", "an answer is drawn as an answer");
    check(document.activeElement === button(), "the keyboard stays on the button");
    button().click();
    await wait(() => said().length === 59 && !button(), "all of them, and no button any more");
    const lines = $("[data-work-timeline]").textContent;
    check(lines.includes("1 step") && lines.includes("Looked.") && lines.includes("3 steps") && !lines.includes("[tool:"), "steps are counted");
    check(!lines.includes("Rules of the program"), "only what the person and the agent said");
    check(said()[0] === "Question 0" && said().filter((text) => text === "47").length === 1, "nothing twice");
    check(asked.join() === "?limit=50&before=60,?limit=50&before=10", "asked for: " + asked);

    await open("ws_before_none");
    check(!button() && said().length === 2, "another session has nothing before it");
    gone = true;
    await open("ws_before_gone");
    button().click();
    await wait(() => $(".work-earlier-error")?.textContent === "No coding session with this id.", "why they do not come");
    check(!button().disabled && said().length === 2, "it can be tried again");
    check(document.documentElement.scrollWidth <= innerWidth, "nothing is wider than the page");
    return "ok";
  } catch (error) {
    return error.stack || error.message;
  } finally {
    window.fetch = real;
  }
})()
