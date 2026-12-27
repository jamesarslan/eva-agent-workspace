// Search finds the page's "Allow everything" entry by both "Allow everything" and "Full access",
// without renaming it.
(async () => {
  const q = sel => document.querySelector(sel);
  const all = sel => [...document.querySelectorAll(sel)];
  const check = (ok, why) => { if (!ok) throw new Error(why); };
  const wait = async (probe, why) => {
    const until = performance.now() + 8000;
    while (!probe()) {
      check(performance.now() < until, why);
      await new Promise(resolve => setTimeout(resolve, 20));
    }
    return probe();
  };
  const openSearch = async () => {
    if (document.body.dataset.rail === "away") {
      q("#chat-threads-btn").click();
      await wait(() => document.body.dataset.rail === "over", "rail");
    }
    q("#cmd-palette-btn").click();
    return wait(() => q("#cmd-palette[open] #cmd-palette-input"), "Search input");
  };
  const findEntry = async (input, text) => {
    input.value = text;
    input.dispatchEvent(new Event("input", { bubbles: true }));
    return wait(() => all('#cmd-palette-list [role="option"]').find(o =>
      o.querySelector(".palette-item-label")?.textContent === "Allow everything"), "Allow everything for: " + text);
  };
  location.hash = "#/";
  await wait(() => q("#chat-input"), "Chat");
  const input = await openSearch();
  const byAllow = await findEntry(input, "Allow everything");
  const byFull = await findEntry(input, "Full access");
  check(byAllow.id === byFull.id, "different entries: " + byAllow.id + " vs " + byFull.id);
  check(!all('#cmd-palette-list .palette-item-label').some(el => el.textContent === "Full access"), "renamed entry");
  input.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
  await wait(() => !q("#cmd-palette[open]"), "Search closed");

  // Settings search also finds Safety & sandbox by both names.
  location.hash = "#/settings";
  const filter = await wait(() => q("#settings-map-filter"), "settings search");
  for (const term of ["Allow everything", "Full access"]) {
    filter.value = term;
    filter.dispatchEvent(new Event("input", { bubbles: true }));
    check(!q("#settings-map-link-safety").hidden, "Safety shortcut missing for: " + term);
  }
  return "ok";
})()
