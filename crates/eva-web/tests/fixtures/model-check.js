// A provider listing a model says nothing about whether this account can use it.
(async () => {
  const original = window.fetch;
  const $ = sel => document.querySelector(sel);
  const assert = (ok, why) => { if (!ok) throw new Error(why); };
  const model = menuKit.row("demo/large", "Demo Large", null, {on:false});
  const account = menuKit.account("shared:demo", "Demo key", ["harness","Eva Native"], [model], {can_check:true, can_refresh:true});
  const plan = menuKit.account("host:claude", "Claude plan", ["claude","Claude Code"], [model], {kind:"claude"});
  const menu = {accounts:[plan, account], current:{chat:{account:plan.id, model:model.id}}};
  const sent = [];
  window.fetch = async (target, options = {}) => {
    const url = new URL(target, location.href);
    if (url.pathname === "/api/local/model-menu" && options.method === "POST") {
      sent.push(JSON.parse(options.body));
      return Response.json({works:sent.length > 1, problem:"The provider refused this model."});
    }
    return menuKit.answer(menu, url, options) || original.call(window, target, options);
  };
  try {
    const {openEditModels} = await import("/ui/model-edit.js");
    const ask = () => $('#model-edit [data-check-model]');
    const status = () => $('#model-edit .model-edit-status');
    await openEditModels(plan.id);
    assert(!ask(), "a subscription was treated as a key");
    $("#model-edit").close();
    await menuKit.until(() => !$("#model-edit"), "closing plan");
    await openEditModels(account.id);
    ask().click();
    assert(status().innerText.includes("demo/large") && status().innerText.includes("charge"), "missing name or price warning");
    status().querySelector("button:last-child").click();
    assert(!sent.length, "sent a check without confirmation");
    for (const result of ["The provider refused this model.", "Demo Large answered."]) {
      ask().click();
      status().querySelector(".primary").click();
      await menuKit.until(() => !$("#model-edit-list").inert && status().innerText.includes(result), "check result " + result);
      assert(!$("#model-edit-list input").checked, "a check enabled a hidden model");
    }
    assert(sent.length === 2 && sent.every(body => body.action === "check" && body.account === account.id && body.model === model.id),
      "the check changed a default or used the wrong account");
    assert($("#model-edit").scrollWidth <= $("#model-edit").clientWidth + 1, "too wide for the screen");
    return "ok";
  } catch (error) {
    return error.stack || String(error);
  } finally { window.fetch = original; }
})()
