const input = () => q("#chat-input"), list = () => q("#chat-mentions");
// The garden chat is a real one of the preview under another title, so that its link opens.
const real_id = await wait(() => q('[data-chat-title="Morning check-in"]')?.dataset.chatId, "the chats");
const ID = "0f9b1c52-5a77-4f0e-9d0e-3f1f6f0a7c11", HREF = "#/chat/eva/" + real_id;
const real = window.fetch, posted = [];
window.fetch = async (request, init) => {
  const url = new URL(request instanceof Request ? request.url : String(request), location.href);
  if (url.pathname === "/api/references") {
    const words = url.searchParams.get("q").toLowerCase();
    const fits = (title, id) => words === id || words.split(" ").every((word) => title.toLowerCase().includes(word));
    return new Response(JSON.stringify({
      chats: [[real_id, "Garden (plan)", "eva"], [ID, "Shed", "forge"]].filter(([id, title]) => fits(title, id))
        .map(([id, title, agent]) => ({ id, title, agent, project_id: "", updated_at: "2026-12-01T00:00:00Z", archived_at: null })),
      sessions: fits("Fix the map", "s1") ? [{ id: "s1", title: "Fix the map", agent: "", project_id: "", updated_at: "2026-12-01T00:00:00Z" }] : [],
    }), { headers: { "content-type": "application/json" } });
  }
  if (init?.method === "POST" && /chat/.test(url.pathname) && init.body) posted.push(String(init.body));
  return real(request, init);
};
const type = (text) => {
  input().focus();
  input().value = text;
  input().setSelectionRange(text.length, text.length);
  input().dispatchEvent(new Event("input", { bubbles: true }));
};
const shown = () => all("#chat-mentions [role=option] strong").map((node) => node.textContent);

// "@" opens the list, letters narrow it, and an address of e-mail does not.
type("Write to me@example");
await pause(300);
check(list().hidden, "a mention inside a word");
type("Compare with @");
await wait(() => !list().hidden && shown().includes("Garden (plan)") && shown().includes("Fix the map"), "all kinds");
check(all("#chat-mentions .ref-group").some((g) => g.textContent === "Agents"), "no agents");
const box = list().getBoundingClientRect();
check(box.left >= 0 && box.right <= innerWidth && box.top >= 0, "the list is outside the window");
type("Compare with @garden");
await wait(() => shown().join() === "Garden (plan)", "one chat, got " + shown());
check(input().getAttribute("aria-activedescendant") === "chat-mention-0", "no active option");
press("Enter", {}, input());
await wait(() => q(".ref-row .ref-chip"), "a chip");
check(input().value === "Compare with @Garden plan " && !posted.length, "Enter sent the message or wrote " + input().value);
check(list().hidden, "the list stayed open");
q(".ref-row .ref-remove").click();
check(input().value === "Compare with " && q(".ref-row").hidden, "the chip did not take its name out");
// Escape closes only the list.
type("Look @fix");
await wait(() => shown().join() === "Fix the map", "the Work session");
press("Escape", {}, input());
check(list().hidden && input().value === "Look @fix", "Escape changed the text");

// A pasted link and a pasted ID become the chat they stand for.
for (const [text, name] of [[location.origin + "/" + HREF, "Garden plan"], [ID, "Shed"]]) {
  type("See ");
  const data = new DataTransfer();
  data.setData("text/plain", text);
  input().dispatchEvent(new ClipboardEvent("paste", { clipboardData: data, bubbles: true, cancelable: true }));
  await wait(() => input().value === "See @" + name + " ", "the pasted " + text + ", got " + input().value);
}
const send = async (text) => {
  const before = all(".chat-msg.is-user").length;
  type(text);
  q("#chat-send-btn").click();
  await wait(() => all(".chat-msg.is-user").length > before && q("#chat-send-btn") && all(".chat-msg").at(-1).matches(".is-assistant"), "an answer to " + text);
};
// An address that is none of Eva's stays text, however odd it is, and the chat still opens.
const odd = "Look [here](#/chat/a%/b) and [there](https://example.com/#/chat/eva/1)";
await send(odd);
check(all(".chat-msg.is-user .chat-bubble").at(-1).textContent === odd, "an odd link was changed");

// What is sent has the link, the bubble shows it as one, and Edit brings the name back.
await send("See @Garden plan please");
await wait(() => q(`.chat-msg.is-user a.ref-chip[href="${HREF}"]`), "the link in the message");
check(posted.some((body) => JSON.parse(body).text?.includes("See [Garden plan](" + HREF + ") please") ||
  body.includes("[Garden plan](" + HREF + ")")), "sent without its link: " + posted);
check(!all(".chat-msg.is-user .chat-bubble").at(-1).textContent.includes("#/chat/"), "the address is shown");
check(q(`.chat-msg.is-user a.ref-chip[href="${HREF}"]`).textContent.trim() === "Garden plan", "the link has another name");
all(".chat-msg.is-user").at(-1).querySelector(".chat-msg-more").click();
all(".menu-item").find((node) => node.textContent.trim() === "Edit…").click();
await wait(() => input().value === "See @Garden plan please" && !q(".ref-row").hidden, "the name in the edit, got " + input().value);
q("#chat-edit-cancel").click();
await wait(() => !q("#chat-editing"), "the edit cancelled");
// The link opens its chat, and the address follows the open chat again.
q(`.chat-msg.is-user a.ref-chip[href="${HREF}"]`).click();
await wait(() => q('#one-list [data-chat-title="Morning check-in"] .is-active') && location.hash === HREF, "the mentioned chat");
await wait(() => q('[data-chat-title="General"]'), "the other chats");
window.fetch = real;
return "ok";
