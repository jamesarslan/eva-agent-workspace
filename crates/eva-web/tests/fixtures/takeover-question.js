// The first account as default asks once whether others may answer for it. A refused key stands on the
// account with the time of the check. A program such as FreeHand can be the default, too.
(async () => {
  const $ = (q) => document.querySelector(q);
  const check = (ok, why) => { if (!ok) throw new Error(why); };
  const block = () => $("#models-takeover");
  const rows = () => [...block().querySelectorAll(".models-order-row")].filter(r => r.offsetWidth);
  const answers = () => $("#models-default-chat .model-trigger-name").textContent;
  const row = (id) => $('.model-account-row[data-account="' + id + '"]');
  const button = (root, text) => [...root.querySelectorAll("button")].find(b => b.offsetWidth && b.textContent.trim() === text);
  const server = async () => (await (await fetch("/api/local/model-menu")).json()).next;
  const post = (path, body) => fetch(path, { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(body) });
  const again = async () => {
    location.hash = "#/today";
    await menuKit.until(() => !block(), "Models did not close");
    location.hash = "#/models";
    await menuKit.until(() => block() && !block().hidden, "Models did not come back");
  };
  try {
    const saved = await (await post("/api/preview/openrouter-account", { label: "Studio", model: "demo/coder", reasoning_effort: "auto", set_default: false })).json();
    const account = saved.id;
    await menuKit.settled(async () => (await (await fetch("/api/local/model-menu")).json()).accounts.some(a => a.id === account), "the account was not saved: " + JSON.stringify(saved));
    location.hash = "#/models";
    await menuKit.until(() => block() && !block().hidden && row(account), "the account is not on the page");
    const before = answers();

    // The model before stays behind the new one. Nobody said that another provider may answer.
    // It asks where the person pressed, and beside the default.
    button(row(account), "Make default for chats").click();
    await menuKit.until(() => row(account).querySelector("[data-takeover-yes]")?.offsetWidth, () => "the row does not ask: " + row(account).innerText);
    const ask = () => block().querySelector("[data-takeover-yes]");
    await menuKit.until(() => answers() === "Demo Coder" && ask()?.offsetWidth, () => "nothing asks: " + block().innerText);
    check(ask().textContent === "Let " + before + " take over", "it names another model: " + ask().textContent);
    check(!rows().length && !$("#models-takeover-on").offsetWidth && (await server()).on === false, "it takes over before somebody said so");
    check(block().scrollWidth <= block().clientWidth + 1, "the question is wider than the page");
    ask().click();
    await menuKit.until(() => rows().length && !ask(), () => "one press is not enough: " + block().innerText);
    check(!row(account).querySelector(".takeover-question"), "the row still asks");
    check((await server()).on === true && rows()[0].textContent.includes(before) && $("#models-takeover-on").checked, "the choice was not saved");

    // A refused key: the mark, the words, the time, and the repair in front.
    await post("/api/preview/model-order", { not_ready: { [account]: "The model server rejected access. Check this connection in Models." } });
    await again();
    await menuKit.until(() => row(account)?.innerText.includes("rejected access"), "the row hides the refused key");
    check(row(account).querySelector(".mark.warn") && /Last checked .+\.$/m.test(row(account).querySelector(".account-problem").textContent), "no time of the last check: " + row(account).innerText);
    await menuKit.until(() => row(account) && button(row(account), "Change the key"), "the repair is hidden behind Manage");
    // The link under an answer opens exactly that.
    location.hash = "#/today";
    await menuKit.until(() => !block(), "Models did not close");
    location.hash = "#/models?repair=" + encodeURIComponent(account);
    await menuKit.until(() => $("#account-key-dialog[open]"), "the link does not start the repair");
    $("#account-key-dialog").close();
    await post("/api/preview/model-order", { not_ready: {} });
    await again();
    await menuKit.until(() => row(account)?.querySelector(".mark.ok") && !row(account).querySelector(".account-problem").textContent, "the problem stays");

    // An account does not go away with its only model.
    const off = (await server()).models.filter(m => m.account === "google");
    check(off.length === 1, "the sample changed");
    block().querySelector('[data-order="' + off[0].id + '"] input').click();
    await menuKit.until(() => button(row("google") || document.body, "Use it again") && row("google").innerText.includes("Not used anywhere"), () => "the account is gone: " + $("#models-other-accounts").innerText);
    button(row("google"), "Use it again").click();
    await menuKit.until(() => row("google") && !button(row("google"), "Use it again"), "it is not used again");
    await menuKit.settled(async () => (await server()).models.find(m => m.id === off[0].id).on, "using it again was not saved");

    // A program with models of its own stands below the models, and can be the default.
    await menuKit.pick("models-default-chat", "FreeHand");
    await menuKit.until(() => answers().includes("FreeHand") && block().innerText.includes("answers by itself"), () => "the program is not the default: " + answers() + " | " + block().innerText);
    check(!ask() && (await server()).can === false, "another model takes over from a program");
    return "ok";
  } catch (error) {
    return error.stack || String(error);
  }
})()
