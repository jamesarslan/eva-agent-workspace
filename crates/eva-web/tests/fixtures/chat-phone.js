(async () => {
  const q = (s) => document.querySelector(s);
  const all = (s) => [...document.querySelectorAll(s)];
  const check = (ok, message) => { if (!ok) throw Error(message); };
  const wait = async (fn, label) => {
    const end = Date.now() + 8000;
    while (!fn()) {
      if (Date.now() > end) throw Error("timeout: " + label + "\n" + (q(".chat-view")?.innerText || "").slice(0, 600));
      await new Promise((done) => setTimeout(done, 15));
    }
  };
  const type = (text) => {
    const input = q("#chat-input");
    input.focus();
    input.value = text;
    input.dispatchEvent(new Event("input", { bubbles: true }));
  };
  // One line of text and one row: Add, mode, model with its level, and the round button; project joins once chosen.
  await wait(() => q("#chat-plus") && q("#chat-send-btn") && !q("#chat-send-btn").hasAttribute("aria-describedby"), "message box");
  const shown = (s) => Boolean(q(s)?.getClientRects().length);
  const checkRow = (parts) => {
    const places = parts.map((s) => q(s).getBoundingClientRect());
    const middles = places.map((r) => Math.round(r.top + r.height / 2));
    check(Math.max(...middles) - Math.min(...middles) <= 2, "one row of controls: " + middles);
    places.forEach((r, i) => check(r.height >= 44 && r.width >= 44 && (!i || r.left >= places[i - 1].right - 1), parts[i] + " is small or covered: " + JSON.stringify(r)));
    check(document.documentElement.scrollWidth <= window.innerWidth, "no sideways scrolling");
  };
  const base = ["#chat-plus", "#chat-composer-mode", "#chat-model-picker", "#chat-send-btn"];
  await wait(() => base.every(shown), "the whole row");
  check(!shown("#chat-composer-project"), "project waits until one is chosen");
  check(q("#chat-plus .box-pick-text")?.getClientRects().length && q("#chat-plus").textContent.trim() === "Add", "Add keeps its word");
  checkRow(base);
  const height = q("#chat-composer-form").getBoundingClientRect().height;
  check(height <= 160, "the message box takes " + Math.round(height) + " px");
  // Mode is an icon with a name. The level of the model stays readable.
  check(!q("#chat-composer-mode .box-pick-text")?.getClientRects().length && /^Mode: ./.test(q("#chat-composer-mode").getAttribute("aria-label")), "mode has no icon with a name");
  check(q("#chat-send-btn").getAttribute("aria-label") === "Send" && !q("#chat-send-btn").textContent.trim(), "the send button says what it does");
  const level = q("#chat-model-picker .model-trigger-effort");
  check(!level || level.scrollWidth <= level.clientWidth + 1, "the level is cut");

  // A list is a sheet from below. The text stays as it was, and one press beside it closes the list.
  const checkSheet = async (id) => {
    await boxKit.open(id);
    const sheet = boxKit.card(id).getBoundingClientRect();
    check(sheet.left === 0 && Math.round(sheet.right) === innerWidth && Math.abs(sheet.bottom - innerHeight) <= 1, id + " is no sheet: " + JSON.stringify(sheet));
    for (const row of boxKit.card(id).querySelectorAll("[data-entry]")) check(row.getBoundingClientRect().height >= 44, "small row: " + row.textContent);
    q("#chat-input").dispatchEvent(new PointerEvent("pointerdown", { bubbles: true }));
    check(!boxKit.card(id) && q("#chat-input").value === "hello", id + " stays open or lost the text");
  };
  type("hello");
  for (const id of ["chat-plus", "chat-composer-mode"]) await checkSheet(id);

  // Choosing a project from Add shows its icon in the same row, and its list is a sheet too.
  await boxKit.open("chat-plus");
  boxKit.row("chat-plus", "project").click();
  await wait(() => boxKit.entries("chat-plus").some((id) => id.startsWith("p_")), "projects in Add");
  boxKit.row("chat-plus", boxKit.entries("chat-plus").find((id) => id.startsWith("p_"))).click();
  await wait(() => shown("#chat-composer-project"), "project icon in the row");
  check(!q("#chat-composer-project .box-pick-text")?.getClientRects().length && /^Folder: ./.test(q("#chat-composer-project").getAttribute("aria-label")), "project has no icon with a name");
  checkRow(["#chat-plus", "#chat-composer-project", "#chat-composer-mode", "#chat-model-picker", "#chat-send-btn"]);
  await checkSheet("chat-composer-project");

  // Signing out while the phone list covers the page clears inert so the sign-in form stays reachable.
  await wait(() => q("#chat-threads-btn") && !q("#chat-threads-btn").hidden, "Chats button");
  q("#chat-threads-btn").click();
  await wait(() => document.body.dataset.rail === "over" && q("#main").inert, "drawer over inert main");
  q("#signout-btn").click();
  await wait(() => !q("#signin-view").hidden, "sign-in screen");
  check(!q("#main").inert && document.body.dataset.rail !== "over", "sign-in trapped behind inert");
  check(q("#signin-view").contains(document.activeElement), "sign-in field lost focus: " + document.activeElement?.id);
  document.dispatchEvent(new KeyboardEvent("keydown", { code: "KeyB", key: "b", ctrlKey: true, bubbles: true, cancelable: true }));
  check(!q("#main").inert && document.body.dataset.rail !== "over", "Ctrl+B trapped sign-in behind inert");
  return "ok";
})()
