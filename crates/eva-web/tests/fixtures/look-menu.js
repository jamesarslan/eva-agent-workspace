const phone = innerWidth < 720, menu = () => q(".menu[role=menu]");
const labels = () => all(".menu-item").map((item) => item.textContent.trim());
const item = (label) => all(".menu-item").find((node) => node.textContent.trim() === label);
const inside = () => {
  const box = menu().getBoundingClientRect();
  return box.left >= 0 && box.top >= 0 && box.right <= innerWidth && box.bottom <= innerHeight;
};
const rightClick = (node, x, y) => {
  const event = new MouseEvent("contextmenu", { bubbles: true, cancelable: true, button: 2, clientX: x, clientY: y });
  node.dispatchEvent(event);
  return event.defaultPrevented;
};
const copied = [];
Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText: async (text) => { copied.push(text); } } });
const sent = [], real = window.fetch;
window.fetch = async (input, init) => {
  const url = new URL(input instanceof Request ? input.url : String(input), location.href);
  if (!url.pathname.endsWith("/branch")) return real(input, init);
  sent.push([url.pathname, JSON.parse(init.body)]);
  return new Response(JSON.stringify({ error: "Not here." }), { status: 404, headers: { "content-type": "application/json" } });
};

// The open chat: its … button, the keyboard, and back to where the focus was.
const opener = await wait(() => q("#chat-actions-btn"), "the button of the open chat");
opener.focus();
opener.click();
await wait(menu, "the menu");
check(inside() && opener.getAttribute("aria-expanded") === "true", "the menu is outside the window");
for (const label of ["Open beside", "Use in a new chat", "Rename…", "Pin", "Move to a project…", "Copy link", "Copy ID", "Export as Markdown", "Archive", "Delete"]) {
  check(item(label), "no " + label + " in " + labels().join());
}
check(document.activeElement === item("Open beside"), "a key press does not start on the first item but on " + document.activeElement.outerHTML.slice(0, 200) + labels());
press("ArrowUp");
check(document.activeElement === item("Delete"), "no way round with the arrow keys");
press("Home");
press("c");
check(document.activeElement === item("Copy link"), "a letter does not find its item");
press("Escape");
check(!menu() && document.activeElement === opener && opener.getAttribute("aria-expanded") === "false", "Escape did not give the focus back");
opener.click();
item("Copy ID").click();
await wait(() => copied.length === 1, "the ID");
opener.click();
item("Copy link").click();
await wait(() => copied.length === 2, "the link");
check(copied[1].endsWith("/" + copied[0]) && copied[1].includes("#/chat/"), "the link does not have the ID: " + copied);

// Pinning, in the same menu, and Escape again.
opener.click();
item("Pin").click();
await wait(() => q("#chat-actions-btn"), "the chat again");
q("#chat-actions-btn").click();
check(item("Unpin"), "the chat was not pinned");
item("Unpin").click();

// A message. Fields, links in answers and selected text keep the browser's own menu.
q('#one-list [data-chat-title="Morning check-in"] .chat-thread-item').click();
let message = await wait(() => all(".chat-msg[data-message-id]").pop(), "a message");
check(!rightClick(q("#chat-input"), 40, 40) && !menu(), "the message box lost its own menu");
check(rightClick(message, innerWidth - 2, innerHeight - 2), "no menu on a message");
check(inside(), "the menu of a message is outside the window");
check(item("Copy") && item("Quote") && item("Branch from here"), "message: " + labels().join());
item("Branch from here").click();
await wait(() => sent.length, "the branch");
check(sent[0][1].message_id === Number(message.dataset.messageId), "another message was branched");
await wait(() => document.body.textContent.includes("Not here."), "what went wrong");
rightClick(message, 60, 200);
item("Quote").click();
await wait(() => q("#chat-input").value.startsWith("> "), "the quote");
const input = q("#chat-input");
input.value = "";
input.dispatchEvent(new Event("input", { bubbles: true }));

message = all(".chat-msg[data-message-id]").pop();
// A finger that rests opens the same menu, and one that moves does not.
const finger = (type, x, y) => message.dispatchEvent(new PointerEvent(type, { bubbles: true, pointerType: "touch", isPrimary: true, clientX: x, clientY: y }));
finger("pointerdown", 80, 200);
finger("pointermove", 80, 240);
await pause(650);
check(!menu(), "scrolling opened a menu");
finger("pointerdown", 80, 200);
await wait(menu, "the menu of a long press");
check(inside(), "a long press opened a menu outside the window");
finger("pointerup", 80, 200);
message.click(); // The click a browser makes of the finger does nothing.
check(menu(), "lifting the finger closed the menu");
document.body.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true }));
check(!menu(), "a press outside did not close the menu");

if (!phone) {
  await pause(750); // Right after a long press, the browser's own event for it is ignored.
  const chat = q(".chat-thread-row[data-chat-id]"), session = q("[data-list-session]");
  rightClick(session, 300, 200);
  check(item("Rename…") && item("Copy ID"), "a Work session in the list: " + labels().join());
  rightClick(chat, 300, 200);
  check(all(".menu").length === 1 && item("Rename…"), "two menus, or no chat menu: " + labels().join());
  q("#one-list [data-key='fold listProjects']").click();
  rightClick(q('.proj-group[data-group="p_web"] .proj-head'), 300, 200);
  check(item("New chat here") && item("Open in Work"), "project: " + labels().join());
  press("Escape", {}, menu());
  check(!menu(), "still open");

  location.hash = "#/agents";
  rightClick(await wait(() => q(".agent-card[data-agent]"), "the agents"), 300, 200);
  check(item("Rename or change…") && item("New chat") && item("Copy ID"), "agent: " + labels().join());
  press("Escape", {}, menu());

  // A Work session, with the keyboard alone. It goes into a new chat across the pages.
  location.hash = "#/work";
  const line = await wait(() => q(".work-session-line .work-session-row"), "the Work sessions");
  line.focus();
  press("F10", { shiftKey: true });
  check(menu() && inside(), "Shift+F10 opened nothing");
  for (const label of ["Open", "Preview", "Rename…", "Copy link", "Copy ID", "Export as Markdown", "Archive", "Delete…"]) {
    check(item(label), "session: no " + label + " in " + labels().join());
  }
  press("Escape");
  check(document.activeElement === line, "the focus did not go back to the session");
  await pause(750); // The browser's own event for the key is ignored too.
  rightClick(q('.work-project-row[data-project-id="p_web"]'), 300, 200);
  check(item("Copy folder path") && item("Rename or change…"), "project in Work: " + labels().join());
  press("Escape", {}, menu());
  press("F10", { shiftKey: true }, line);
  item("Use in a new chat").click();
  await wait(() => location.hash === "#/" && q(".ref-row .ref-chip") && q("#chat-input").value.startsWith("@"), "the session in a new chat");
}
window.fetch = real;
return "ok";
