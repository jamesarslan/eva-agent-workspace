// An agent that usually works in a project gets a chat without one when the person chose none. Left
// out of the request, Eva would take the usual project.
(async () => {
  const original = window.fetch;
  const $ = (selector) => document.querySelector(selector);
  const wait = menuKit.until;
  const made = [], posts = [];
  window.fetch = async (target, options = {}) => {
    const url = new URL(target, location.href), get = (options.method || "GET") === "GET";
    if (url.pathname === "/api/dots/eva/threads") {
      if (get) return Response.json({ threads: [] });
      const body = JSON.parse(options.body), usual = "p_usual";
      made.push(body);
      return Response.json({ thread: { id: "new", dot_id: "eva", title: body.title, project_id: (body.project_id ?? usual) || null,
        created_at: "2026-12-04T07:00:00Z", updated_at: "2026-12-04T07:00:00Z" } });
    }
    if (url.pathname === "/api/dots/eva/messages" && get) return Response.json({ messages: [] });
    if (url.pathname.startsWith("/api/dots/eva/chat/")) {
      posts.push(JSON.parse(options.body));
      return Response.json({ error: "That is all for this check." }, { status: 409 });
    }
    return original.call(window, target, options);
  };
  try {
    location.hash = "#/";
    await wait(() => $("#chat-input"), "Chat");
    $("#refresh-btn").click();
    await wait(() => $("#chat-input"), "Chat again");
    const input = $("#chat-input");
    input.value = "Hello";
    input.dispatchEvent(new Event("input", { bubbles: true }));
    await wait(() => !$("#chat-send-btn").disabled, "cannot send");
    $("#chat-send-btn").click();
    await wait(() => posts.length, () => "nothing was sent: " + JSON.stringify(made) + " " + ($(".studio-note.error, .chat-error, [role=alert]")?.textContent || ""));
    if (made.length !== 1 || made[0].project_id !== "") throw new Error("the new chat asked for " + JSON.stringify(made));
    return "ok";
  } catch (e) {
    return e.message + "\n" + location.href;
  } finally {
    window.fetch = original;
  }
})()
