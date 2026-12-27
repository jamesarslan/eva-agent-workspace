// "This model answers. If it cannot, the next one takes over." One list below the default model.
(async () => {
  const $ = (q) => document.querySelector(q);
  const check = (ok, why) => { if (!ok) throw new Error(why); };
  const button = (root, text) => [...root.querySelectorAll("button")].find(b => b.textContent.trim() === text);
  const block = () => $("#models-takeover");
  const rows = () => [...block().querySelectorAll(".models-order-row")];
  const row = (id) => block().querySelector('[data-order="' + id + '"]');
  const order = () => rows().map(n => n.dataset.order).join();
  const answers = () => $("#models-default-chat .model-trigger-name").textContent;
  const asks = (id) => row(id).querySelector('input[role="switch"]');
  const server = async () => (await (await fetch("/api/local/model-menu")).json()).next;
  const preview = (body) => fetch("/api/preview/model-order", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(body) });
  try {
    location.hash = "#/models";
    await menuKit.until(() => block() && !block().hidden && rows().length > 1, "the list of what takes over");
    // The model that answers is named once: in the picker, not again as number one of the list.
    check(answers() === "Qwen2.5 Coder 14B", "wrong default: " + answers());
    check(order() === "vertex-main,cli-backup,remote-off", "wrong list: " + order());
    check($("#models-takeover-on").checked && !$("#models-fallback"), "the switch is off, or there is a second list");
    check(row("remote-off").textContent.includes("Switched off in the settings file") && asks("remote-off").disabled, "a model that is off in the file is not told apart");
    check(document.documentElement.scrollWidth <= innerWidth + 1, "the page is wider than the screen");
    // Buttons are enough on a phone, and large enough for a finger.
    if (innerWidth < 640) for (const b of row("vertex-main").querySelectorAll("button")) check(b.getBoundingClientRect().height >= 39, "small button: " + b.outerHTML.slice(0, 90));

    // One press makes another model the default. The one before is then the first that takes over.
    button(row("vertex-main"), "Make default").click();
    await menuKit.until(() => answers() === "Gemini Pro" && order() === "local-gpu,cli-backup,remote-off", () => answers() + ": " + order());
    check((await server()).first === "vertex-main", "the server has another default");

    // Order: with the buttons, with the keyboard, and by dragging. The default never changes by it.
    row("cli-backup").querySelector(".models-order-up").click();
    await menuKit.until(() => order() === "cli-backup,local-gpu,remote-off", () => "arrow: " + order());
    // This press comes while the one before is still being saved.
    row("local-gpu").focus();
    document.activeElement.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowUp", altKey: true, bubbles: true, cancelable: true }));
    await menuKit.until(() => order() === "local-gpu,cli-backup,remote-off", () => "keyboard: " + order());
    await menuKit.until(() => document.activeElement?.dataset.order === "local-gpu", "the keyboard lost its place");
    const data = new DataTransfer();
    row("cli-backup").dispatchEvent(new DragEvent("dragstart", { bubbles: true, dataTransfer: data }));
    row("local-gpu").dispatchEvent(new DragEvent("drop", { bubbles: true, cancelable: true, dataTransfer: data }));
    await menuKit.until(() => order() === "cli-backup,local-gpu,remote-off", () => "drag: " + order());
    const kept = async () => (await server()).models.map(m => m.id).join();
    await menuKit.settled(async () => await kept() === "cli-backup,local-gpu,remote-off", "not all quick changes were saved");
    check(answers() === "Gemini Pro", "a new order changed the default");

    // A model of the settings file is used everywhere or nowhere, and the switch says so before the press.
    check(row("local-gpu").querySelector(".models-switch-word").textContent === "Used everywhere", "the switch has no word");
    asks("local-gpu").click();
    await menuKit.until(() => row("local-gpu").textContent.includes("Not used anywhere"), "still used");
    check(!asks("local-gpu").checked && !row("local-gpu").querySelector("button"), "a model that is turned off has buttons that do nothing for it");
    asks("local-gpu").click();
    await menuKit.until(() => asks("local-gpu").checked && button(row("local-gpu"), "Make default"), "not back");
    await menuKit.settled(async () => (await server()).models.find(m => m.id === "local-gpu").on, "the model that is back was not saved");

    // A change that cannot be saved says why and changes nothing.
    await preview({ fail_storage: true });
    asks("local-gpu").click();
    await menuKit.until(() => block().querySelector(".field-error").textContent.includes("nothing was changed"), () => "no reason shown: " + block().querySelector(".field-error").textContent + " | " + row("local-gpu").textContent);
    await menuKit.until(() => asks("local-gpu").checked, "a change that failed looks saved");
    await preview({ fail_storage: false });

    // One switch says that only the default answers.
    $("#models-takeover-on").click();
    await menuKit.until(() => !rows().some(r => r.offsetWidth), "the list stays without takeover");
    check(block().textContent.includes("Only this model answers.") && (await server()).on === false, "it does not say who answers");
    $("#models-takeover-on").click();
    await menuKit.until(() => rows().some(r => r.offsetWidth), "the list did not come back");

    // The Settings page has no second place for this.
    check(!document.querySelector("#settings-models-order-panel [data-order-action]"), "a second place changes the order");
    return "ok";
  } catch (error) {
    return error.stack || String(error);
  }
})()
