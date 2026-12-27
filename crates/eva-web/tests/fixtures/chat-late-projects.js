(async () => {
  // The person opens the list of projects before the projects have come.
  const list = "chat-composer-project";
  await boxKit.until(() => boxKit.button(list) && !boxKit.button(list).disabled, "no button for a project");
  boxKit.button(list).click();
  await boxKit.until(() => boxKit.card(list)?.textContent.includes("Loading…"), "the list does not say that it waits");
  if (boxKit.entries(list).length) throw Error("a list that looks finished: " + boxKit.entries(list));
  window.endSlowChecks();
  await boxKit.until(() => boxKit.entries(list).some((id) => id.startsWith("p_")), "the open list stays empty: " + boxKit.entries(list));
  if (boxKit.card(list).textContent.includes("Loading…")) throw Error("still loading");
  if (!boxKit.card(list).contains(document.activeElement)) throw Error("the list lost the focus");
  await boxKit.close(list);
  return "ok";
})()
