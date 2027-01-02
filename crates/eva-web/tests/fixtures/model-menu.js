// The menu of models itself: search, filters, accounts, stars and the keyboard, with as many models
// as OpenRouter has, and the order of the models that stand in. Every answer is made up.
(async () => {
  const original = window.fetch;
  const $ = (selector) => document.querySelector(selector);
  const check = (ok, why) => { if (!ok) throw new Error(why); };
  const id = "models-default-chat", list = () => menuKit.rows(id).map(menuKit.name);
  const eva = ["harness", "Eva Native"], levels = { efforts: ["off", "low", "high"], default_effort: "low" };
  const row = (model, name, more) => menuKit.row(model, name, { engine: "harness", profile: "shared:studio" }, more);
  const menu = { accounts: [
    menuKit.account("lane:desk", "Desk", eva, [menuKit.row("desk-small", "Desk Small", { engine: "harness", model: "lane:desk" }, { free: true })], { local: true, kind: "local" }),
    menuKit.account("shared:studio", "Studio router", eva, [
      row("demo/coder", "Demo Coder", { ...levels, tools: true, price: { input: 0.08, output: 0.1 } }),
      row("demo/free", "Demo Free", { free: true, images: true }),
      ...Array.from({ length: 600 }, (_, n) => row("maker/model-" + n, "Maker Model " + n, { efforts: ["low"], default_effort: "low" })),
    ], { kind: "openrouter", can_refresh: true, can_add: true }),
    menuKit.account("host:claude", "Claude plan", ["claude", "Claude Code"], [menuKit.row("sonnet", "Demo Sonnet", { engine: "claude", model: "sonnet" })],
      {kind:"claude", problem:"Sign in again.", fix:"sign_in"}),
  ], current: { chat: { account: "shared:studio", model: "demo/coder", effort: "high", label: "Demo Coder", engine: "Eva Native", route: { engine: "harness", profile: "shared:studio", model: "" } } } };
  const hidden = menuKit.account("shared:studio", "Studio router", eva, [row("rare/one", "Rare One", { on: false, route: null })], { kind: "openrouter" });
  window.fetch = async (target, options = {}) => {
    const url = new URL(target, location.href);
    if (url.pathname === "/api/local/model-menu" && url.searchParams.get("search") === "rare") return Response.json({ accounts: [hidden] });
    return menuKit.answer(menu, url, options) || original.call(window, target, options);
  };
  const phone = innerWidth < 700;
  const root = () => menuKit.menu(id);
  const press = (key, more) => document.activeElement.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, ...more }));
  const type = (text) => {
    const field = $("#" + id + "-search");
    field.focus();
    field.value = text;
    field.dispatchEvent(new Event("input", { bubbles: true }));
  };
  const active = () => root().querySelector(".model-row.is-active .model-row-name")?.textContent;
  const tool = (name) => root().querySelector('[data-tool="' + name + '"]');
  const label = (name) => tool(name).textContent.trim();
  const tick = (selector) => { const node = root().querySelector(selector); check(node, "missing " + selector); node.click(); };
  try {
    location.hash = "#/models";
    await menuKit.until(() => $("#" + id) && !$("#models-defaults").hidden, "the Models page");
    await menuKit.open(id);
    check(root().scrollWidth <= root().clientWidth + 1, "the menu is wider than its box");
    // The programs come from another answer of the server, which an open menu takes in when it arrives.
    await menuKit.until(() => list().includes("Classic"), "the open menu does not take in the programs");
    const programs = list().slice(604);
    check(list()[603] === "Demo Sonnet" && programs.includes("FreeHand") && programs.includes("Classic") && !programs.includes("Claude Code"),
      "the models, and then the programs without models here: " + list().slice(600));
    const groups = [...root().querySelectorAll(".model-group")].map(n => n.innerText.replace(/\s+/g, " ").trim());
    check(groups.join("|") === "Desk runs in Eva Native|Studio router runs in Eva Native|Claude plan runs in Claude Code|Other programs", "wrong groups: " + groups);
    const now = menuKit.find(id, "Demo Coder");
    check(now.getAttribute("aria-selected") === "true" && now.querySelector(".model-row-level").textContent === "High", "the model in use has no tick or level");

    check($("#" + id).closest(".models-default").querySelector(".row-meta").textContent.includes("Eva Native"), "no program for the saved model");
    // Its last level in another chat is different. Clicking the checked model keeps High.
    now.click();
    await menuKit.until(() => menu.asked?.some(body => body.action === "default"), "the checked model was not picked");
    check(menu.asked.find(body => body.action === "default").effort === "high", "the row forgot the displayed level");
    await menuKit.open(id);

    // Typing answers at once, also with this many models.
    const start = performance.now();
    type("maker 599");
    check(performance.now() - start < 1000, "one letter takes " + (performance.now() - start) + " ms");
    check(list().join() === "Maker Model 599", "wrong search: " + list());
    type("claude");
    check(list().join() === "Demo Sonnet", "an account is not found by its name: " + list());
    check(root().innerText.includes("Sign in again.") && root().querySelector('a[href="#/models?repair=host%3Aclaude"]'),
      "search hid a known problem with the subscription");
    type("nothing like this");
    check(root().innerText.includes("Add it below when you know its ID"), "an empty search says nothing");
    type("rare");
    await menuKit.until(() => list().join() === "Rare One" && root().innerText.includes("Not in your menu yet"), "a model that is switched off is not found");
    type("");

    // Filters and accounts narrow the list and say so.
    tool("filters").click();
    tick('[data-filter="plans"]');
    check(list().join() === "Demo Sonnet", "subscriptions included a key or local model");
    tick('[data-filter="ready"]');
    check(list().length === 0, "a known sign-in failure was shown as ready");
    tick('[data-filter="plans"]');
    check(list().length === 603, "other working accounts disappeared");
    tick('[data-filter="ready"]');
    tick('[data-filter="free"]');
    check(list().join() === "Desk Small,Demo Free" && label("filters") === "Filter · 1", "wrong free models: " + list());
    tick('[data-filter="images"]');
    check(list().join() === "Demo Free", "two filters do not narrow: " + list());
    tick('[data-filter="free"]');
    tick('[data-filter="images"]');
    tool("providers").click();
    tick('[data-provider="host:claude"]');
    check(list().join() === "Demo Sonnet" && label("providers") === "Claude plan", "one account is not alone: " + list());
    tick('[data-provider=""]');
    check(list().length === 604 + programs.length && label("providers") === "All providers", "the other accounts did not come back");
    tool("providers").click();
    tick('.model-row[data-model="maker/model-7"] [data-act="star"]');
    await menuKit.until(() => list()[1] === "Maker Model 7", () => "a favourite is not at the top of its account: " + list().slice(0, 4));
    check(menu.asked.at(-1).action === "favourite" && menu.asked.at(-1).on === true, "the star was not saved");

    // The keyboard does everything: down, right for the levels, back, Enter and Escape.
    type("demo co");
    check(active() === "Demo Coder", "the first hit is not marked: " + active());
    press("ArrowRight");
    const side = () => root().querySelector(".model-menu-side:not([hidden])");
    check(side() && document.activeElement.dataset.side === "level-high", "the right arrow did not open the levels");
    check(root().querySelector('[data-side="thinking"]').getAttribute("aria-checked") === "true", "Thinking is missing");
    press("Escape");
    check(root() && !side(), "Escape closed more than the side menu");
    type("demo");
    press("ArrowDown");
    check(active() === "Demo Free", "the down arrow did not move: " + active());
    $("#" + id + "-search").focus();
    press("Escape");
    check(!root() && document.activeElement.id === id, "Escape did not lead back to the button");
    await menuKit.open(id);
    type("demo free");
    press("Enter");
    await menuKit.until(() => menu.asked.at(-1).action === "default", "Enter chose nothing");
    check(menu.asked.at(-1).model === "demo/free" && menu.asked.at(-1).place === "chat", "Enter chose another model");
    await menuKit.level(id, "Demo Coder", "Low");
    await menuKit.until(() => menu.asked.at(-1).effort === "low", "the level was not saved with the default");
    await menuKit.open(id);
    menuKit.find(id, "Demo Coder").querySelector('[data-act="side"]').click();
    if (phone) check(side().getBoundingClientRect().width > innerWidth * 0.8, "the levels do not fill the sheet on a phone");
    tick('[data-side="thinking"]');
    await menuKit.until(() => menu.asked.at(-1).effort === "off", "Thinking was not switched off");

    check(document.documentElement.scrollWidth <= innerWidth + 1, "the page is wider than the screen");

    // A provider refresh already on the way cannot replace a newer default.
    const { loadMenu, refreshMenu } = await import("/ui/model-store.js");
    const { chatModelButton } = await import("/ui/chat-model-button.js");
    const prior = window.fetch;
    let release;
    window.fetch = (url, opts = {}) => {
      const response = prior(url, opts);
      return new URL(url, location.href).pathname === "/api/local/model-menu" && opts.method === "POST" && JSON.parse(opts.body).action === "refresh"
        ? new Promise(resolve => { release = () => resolve(response); }) : response;
    };
    const refreshing = refreshMenu();
    await menuKit.until(() => release, "provider refresh did not start");
    const route = { engine: "omp", profile: "", model: "demo/second" };
    menu.accounts.push(menuKit.account("omp:demo", "Demo in OMP", ["omp", "OMP"], [
      menuKit.row("demo/second", "Demo Second", route, { efforts: ["medium", "high"] })]));
    menu.current.chat = { account: "omp:demo", model: "demo/second", effort: "high", route };
    await loadMenu({ force: true });
    release();
    await refreshing;
    check(menuKit.shown(id) === "Demo Second · High", "a late refresh replaced the default");
    const button = chatModelButton({ engine: "omp", profile: "", selector: "", omp: { model: "demo/first", level: "medium", presets: [] } });
    check(button.querySelector(".model-trigger-name").textContent === "Demo Second" &&
      button.querySelector(".model-trigger-effort").textContent === "High", "new chat showed OMP's startup model instead of the saved choice");
    return "ok";
  } catch (error) {
    return error.stack || String(error);
  } finally {
    window.fetch = original;
  }
})();
