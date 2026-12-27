(async () => {
  const prior = window.fetch;
  const check = (ok, why) => { if (!ok) throw new Error(why); };
  const $ = sel => document.querySelector(sel);
  const type = (selector, value) => {
    const field = $(selector);
    field.value = value;
    field.dispatchEvent(new Event("input", { bubbles: true }));
  };
  const id = "models-default-chat", base = "demo/demo-v4.1-flash-1214", exact = base + ":nitro";
  const studio = "shared:studio", desk = "shared:desk";
  const account = (key, rows) => menuKit.account(key, key === desk ? "Desk" : "Studio", ["harness", "Eva Native"], rows,
    { kind: "openrouter", can_nitro: true });
  const menu = { accounts: [studio, desk].map(key => account(key,
    [menuKit.row(base, "Demo Flash", { engine: "harness", profile: key })])), asked: [] };
  const offer = (key, name = "Demo Flash :nitro") => account(key,
    [menuKit.row(exact, name, null, { efforts: ["low", "high"], engines: ["harness"], on: false })]);
  let release, delay = false, scoped = false, reject = true, readOld = false;
  window.fetch = async (target, options = {}) => {
    const url = new URL(target, location.href);
    if (url.pathname !== "/api/local/model-menu") return prior.call(window, target, options);
    const query = url.searchParams.get("search");
    if (query === exact && delay && !url.searchParams.has("account")) {
      await new Promise(done => { release = done; });
      const old = Response.json({ accounts: [offer(desk, "Old result")] });
      const read = old.json.bind(old);
      old.json = async () => {
        const answer = await read();
        readOld = true;
        return answer;
      };
      return old;
    }
    if (query === exact || query === ":nitro") {
      scoped ||= url.searchParams.get("account") === desk;
      return Response.json({ accounts: [offer(studio), offer(desk)] });
    }
    if (options.method === "POST") {
      const body = JSON.parse(options.body);
      if (body.action === "choose") {
        menu.asked.push(body);
        if (reject) return Response.json({ message: "Refresh the models." }, { status: 404 });
        const saved = menuKit.row(exact, "Demo Flash :nitro", { engine: "harness", profile: "shared:chosen" });
        menu.accounts.find(a => a.id === body.account).models.push(saved);
        return Response.json({ ...body, route: saved.route });
      }
    }
    return menuKit.answer(menu, url, options);
  };
  try {
    location.hash = "#/models?tab=library";
    await menuKit.until(() => $("#models-search"), "no library");
    type("#models-search", exact);
    await menuKit.until(() => document.querySelectorAll(".library-item").length === 2, "missing Nitro in the library");
    check($(".library-item").innerText.includes("may cost more"), "no cost warning in the library");
    $(".library-item").click();
    check($(".library-model-id").innerText.includes(exact) && $(".library-model-id").innerText.includes("may cost more"),
      "the library lost the exact ID or warning");
    $(".library-dialog .dialog-head button").click();
    location.hash = "#/models";
    await menuKit.open(id);
    const search = text => type("#" + id + "-search", text);
    const rows = () => menuKit.rows(id);
    search(":nitro");
    await menuKit.until(() => rows().length === 2, "the menu merged two accounts");
    delay = true;
    search(exact);
    await menuKit.until(() => release, "no search across both accounts");
    $('[data-tool="providers"]').click();
    $('[data-provider="shared:desk"]').click();
    $('[data-tool="providers"]').click();
    const correct = () => rows().length === 1 && rows()[0].dataset.account === desk && rows()[0].dataset.model === exact;
    // Rows use content-visibility: auto. A newly inserted row can have empty innerText
    // until the browser has laid out its contents, even after an animation frame.
    const visible = () => correct() && rows()[0].innerText.length > 0;
    await menuKit.until(() => scoped && visible(), "wrong or invisible account or model in the filtered result");
    check(menuKit.name(rows()[0]) === "Demo Flash :nitro" && rows()[0].innerText.includes("may cost more"), "missing warning before late result");
    delay = false;
    release();
    // A frame may arrive before the first search has even read its response.
    await menuKit.until(() => readOld, "the delayed response was never read");
    await new Promise(done => requestAnimationFrame(done));
    await menuKit.until(visible, "the late result changed or hid the selected account or model");
    const row = rows()[0];
    check(menuKit.name(row) === "Demo Flash :nitro", "the delayed search replaced the selected result");
    check(row.innerText.includes("may cost more"), "missing warning after late result");
    check(!row.querySelector('[data-act="star"]') && !menu.asked.length, "a temporary result could be saved while browsing");
    row.click();
    await menuKit.until(() => $(".model-menu .is-problem"), "no feedback for a rejected route");
    check(menu.asked.length === 1 && menu.asked[0].action === "choose", "saved a rejected result");
    reject = false;
    await menuKit.level(id, "Demo Flash :nitro", "High", desk);
    await menuKit.until(() => menu.asked.at(-1)?.action === "default", "no default after selection");
    const pick = menu.asked.at(-1);
    check(pick.account === desk && pick.model === exact && pick.effort === "high", "lost the account, ID or level");
    check(menu.asked[1].action === "choose" && menu.asked[2].action === "level", "saved a level before its route");
    location.hash = "#/models?tab=library";
    await menuKit.until(() => $("#models-search"), "no library after selection");
    type("#models-search", exact);
    await menuKit.until(() => $(".library-item")?.innerText.includes("Studio"), "missing route in the library");
    $(".library-item").click();
    $(".library-dialog .actions .primary").click();
    await menuKit.until(() => location.hash === "#/chat/eva/th-main", "the library did not transfer to Chat");
    const chosen = menu.asked.findLast(body => body.action === "choose");
    check(chosen.account === studio && chosen.model === exact, "the library used the other account");
    return "ok";
  } catch (error) {
    return error.stack || String(error);
  } finally {
    localStorage.removeItem("eva.models.providers");
    window.fetch = prior;
  }
})();
