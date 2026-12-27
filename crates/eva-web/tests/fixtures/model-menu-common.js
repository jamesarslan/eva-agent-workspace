// Shared by the checks that use the menu of models: a made-up answer of the server, and what a
// person does with the menu in the real page.
const menuKit = {
  row: (id, name, route, more = {}) => ({ id, model: id, name, detail: "", efforts: [], default_effort: "", effort: "", context: null,
    tools: null, images: null, price: null, free: false, favourite: false, on: true, custom: false, engines: [route?.engine],
    route: route && { profile: "", model: "", work: { harness: "", preset: "", model_connection: "", model: "" }, ...route }, ...more }),
  account: (id, name, engine, models, more = {}) => ({ id, name, kind: "api", kind_label: "API key", engine: engine[0], engine_label: engine[1],
    state: "ready", detail: "", found: false, local: false, doubled: false, total: models.length, on: models.filter(m => m.on).length,
    listed_at: 0, stale: false, problem: "", can_refresh: false, can_add: false, can_check: false, models, ...more }),

  // Answers for `/api/local/model-menu`. `menu` is { accounts, current, asked }; changes land in it.
  answer(menu, url, options = {}) {
    if (url.pathname !== "/api/local/model-menu") return null;
    const view = () => Response.json({ accounts: menu.accounts, current: { chat: null, work: null, ...menu.current }, next: menu.next, chosen: {}, stale: false, refreshed_at: 0 });
    if ((options.method || "GET") === "GET") return url.searchParams.has("search") ? Response.json({ accounts: [] }) : view();
    const body = JSON.parse(options.body);
    (menu.asked ||= []).push(body);
    const row = menu.accounts.find(a => a.id === body.account)?.models.find(m => m.id === body.model);
    if (body.action === "level") row.effort = body.effort;
    if (body.action === "favourite") row.favourite = body.on;
    return body.action === "refresh" ? view() : Response.json({ ok: true });
  },

  menu: (id) => document.getElementById(id + "-menu"),
  shown: (id) => [...document.querySelectorAll("#" + id + " .model-trigger-name, #" + id + " .model-trigger-effort")].map(n => n.textContent).join(" · "),
  rows: (id) => [...menuKit.menu(id).querySelectorAll(".model-row")],
  name: (row) => row.querySelector(".model-row-name").textContent,
  // One row by its name, and by its account when two accounts offer the same model.
  find: (id, name, account) => menuKit.rows(id).find(r => menuKit.name(r) === name && (!account || r.dataset.account === account)),
  async until(probe, why) {
    const end = performance.now() + 30000;
    while (!probe()) {
      if (performance.now() > end) throw new Error(typeof why === "function" ? why() : why);
      await new Promise(resolve => setTimeout(resolve, 15));
    }
  },
  // The same for something that only the server knows: the page shows a change before it is saved.
  async settled(probe, why) {
    const end = performance.now() + 30000;
    while (!(await probe())) {
      if (performance.now() > end) throw new Error(why);
      await new Promise(resolve => setTimeout(resolve, 30));
    }
  },
  async open(id) {
    await menuKit.until(() => document.getElementById(id) && !document.getElementById(id).disabled, "no model button " + id);
    if (!menuKit.menu(id)) document.getElementById(id).click();
    // In the message box the level comes first, and the menu is behind the model's name.
    document.querySelector("#" + id + "-card .box-level-model")?.click();
    await menuKit.until(() => menuKit.menu(id)?.querySelector(".model-row"), "the model menu is empty");
    const box = menuKit.menu(id).getBoundingClientRect();
    if (box.top < -1 || box.left < -1 || box.right > innerWidth + 1 || box.bottom > innerHeight + 1) throw new Error("the model menu is outside the screen");
  },
  async pick(id, name, account) {
    await menuKit.open(id);
    await menuKit.until(() => menuKit.find(id, name, account), () => "no model " + name + " in: " + menuKit.rows(id).map(menuKit.name));
    menuKit.find(id, name, account).click();
    await menuKit.until(() => !menuKit.menu(id), "the menu stayed open after " + name);
  },
  // Open the side menu of a model and return the names of its levels.
  async levels(id, name, account) {
    await menuKit.open(id);
    await menuKit.until(() => menuKit.find(id, name, account), () => "no model " + name + " in: " + menuKit.rows(id).map(menuKit.name));
    menuKit.find(id, name, account).querySelector('[data-act="side"]').click();
    await menuKit.until(() => menuKit.menu(id).querySelector(".model-side-head strong")?.textContent === name, "no side menu for " + name);
    return menuKit.sideItems(id).map(menuKit.sideName);
  },
  sideItems: (id) => [...menuKit.menu(id).querySelectorAll('.model-menu-side [role="radio"]')],
  sideName: (item) => item.querySelector(".model-side-text span").textContent,
  async level(id, name, level, account) {
    const levels = await menuKit.levels(id, name, account);
    const item = menuKit.sideItems(id).find(i => menuKit.sideName(i) === level);
    if (!item) throw new Error("no level " + level + " for " + name + " in: " + levels);
    item.click();
    await menuKit.until(() => !menuKit.menu(id), "the menu stayed open after " + level);
  },
};
