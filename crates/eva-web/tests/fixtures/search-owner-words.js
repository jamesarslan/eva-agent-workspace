// Search (Ctrl/Cmd K) finds existing pages and settings by the owner's plain words.
(async () => {
  const q = (s) => document.querySelector(s);
  const all = (s) => [...document.querySelectorAll(s)];
  const check = (ok, why) => { if (!ok) throw Error(why); };
  const wait = async (fn, label) => {
    const end = Date.now() + 8000;
    while (!fn()) {
      if (Date.now() > end) throw Error("timeout: " + label);
      await new Promise((done) => setTimeout(done, 15));
    }
    return fn();
  };
  const queries = [
    "full access",
    "allow everything",
    "smart",
    "no questions",
    "mode",
    "gemini",
    "gemini key",
    "undo",
    "nickname",
    "archived",
    "judge",
    "phone",
  ];
  await wait(() => q("#cmd-palette-btn"), "search button");
  q("#cmd-palette-btn").click();
  const input = await wait(() => q("#cmd-palette[open] #cmd-palette-input"), "search dialog");
  for (const term of queries) {
    input.value = term;
    input.dispatchEvent(new Event("input", { bubbles: true }));
    await wait(() => all('#cmd-palette-list [role="option"]').length > 0, "options for " + term);
    const hits = all('#cmd-palette-list [role="option"]').filter((o) => o.id !== "cmd-opt-ask-eva" && !o.id.startsWith("cmd-opt-chat-"));
    check(hits.length > 0, "Search found no page/setting for '" + term + "'");
  }
  return "ok";
})()
