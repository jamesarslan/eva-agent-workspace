(async () => {
  // "New chat" pressed before the page has read anything: the rest still arrives, behind the new chat.
  const q = (s) => document.querySelector(s);
  const list = "chat-composer-project";
  await boxKit.until(() => q("#nav-new") && q("#chat-input"), "no page to press on");
  if (q('#one-list [data-key="fold listProjects"]')) throw Error("the projects were there already");
  q("#nav-new").click();
  const input = q("#chat-input");
  input.value = "Keep typing";
  input.dispatchEvent(new Event("input", { bubbles: true }));
  window.endSlowStart();
  await boxKit.until(() => q("#one-list .chat-thread-row") && q('#one-list [data-key="fold listProjects"]'), "the chats and projects never came");
  await boxKit.until(() => boxKit.button(list) && !boxKit.button(list).disabled, "no button for a project");
  await boxKit.open(list);
  if (!boxKit.entries(list).some((id) => id.startsWith("p_"))) throw Error("no projects: " + boxKit.entries(list));
  await boxKit.close(list);
  if (q("#chat-input").value !== "Keep typing") throw Error("the draft is gone: " + q("#chat-input").value);
  if (q(".chat-thread .chat-msg")) throw Error("an old chat took the place of the new one");
  return "ok";
})()
