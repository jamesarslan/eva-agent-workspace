(async () => {
  const q = s => document.querySelector(s);
  const key = name => q('[data-key="' + name + '"]');
  const check = (ok, why) => { if (!ok) throw Error(innerWidth + "px " + why); };
  const phone = innerWidth < 600;
  const show = async () => {
    if (!phone || document.body.dataset.rail === "over") return;
    q("#chat-threads-btn").click();
    await boxKit.until(() => document.body.dataset.rail === "over", "open sidebar");
  };
  const type = text => {
    q("#chat-input").value = text;
    q("#chat-input").dispatchEvent(new Event("input", { bubbles:true }));
  };
  const choose = async (name, hash, draft) => {
    await show();
    key(name).click();
    await boxKit.until(() => location.hash === hash && q("#chat-input:enabled")?.value === draft,
      name + " did not restore the expected chat and draft");
    check(!phone || document.body.dataset.rail !== "over", "drawer stayed open");
  };
  await boxKit.until(() => key("bot scout")?.title.startsWith("Resume chat") &&
    key("bot pin builder")?.getAttribute("aria-pressed") === "true", "listed chats and saved pins");
  await show();
  check(q(".rail-bot").dataset.bot === "builder", "saved pin leads");
  check(!key("bot review"), "compact list");
  key("more bots").click();
  check(key("bot review") && !key("bot paused") && !key("bot forge"), "only available bots");
  for (const node of document.querySelectorAll(".rail-bots,.rail-bot,.rail-bot-open"))
    check(node.scrollWidth <= node.clientWidth + 1, "long names fit " + node.className);
  if (phone) {
    check(key("bot review").offsetHeight >= 44 && key("bot pin review").offsetHeight >= 44, "touch targets");
    check(getComputedStyle(key("bot pin review")).opacity === "1", "pin visible without hover");
  }
  key("bot pin builder").click();
  key("bot pin scout").focus();
  key("bot pin scout").click();
  check(q(".rail-bot").dataset.bot === "scout" && document.activeElement === key("bot pin scout"), "pin moves with focus");
  check(key("bot pin scout").title.includes("on this device"), "local pin explained");
  key("more bots").click();

  type("Draft for Eva");
  await choose("bot scout", "#/chat/scout/th-scout-1", "");
  await choose("bot plus scout", "#/", "");
  type("Unsent draft for Scout");
  await choose("bot eva", "#/chat/eva/th-main", "Draft for Eva");
  check(key("bot scout").title.startsWith("Resume draft"), "draft takes priority");
  await choose("bot scout", "#/", "Unsent draft for Scout");
  await show();
  key("create bot").click();
  await boxKit.until(() => q(phone ? "#chat-schedule[open]" : "dialog.agent-editor[open]"), "bot setup dialog");
  if (phone) check(q("#schedule-title").textContent === "Create a chat assistant", "hosted setup");
  check(window.botWrites.length === 0, "opening a bot must not send or edit " + window.botWrites);
  return "ok";
})()
