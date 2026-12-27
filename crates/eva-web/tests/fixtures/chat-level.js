// The level of a model is a slider with one stop for each level the model takes. The arrow keys, a
// tap and the way back use the same path, and nothing else on the page changes.
(async () => {
  const original = window.fetch;
  const $ = (selector) => document.querySelector(selector);
  const check = (ok, why) => { if (!ok) throw new Error(innerWidth + "px: " + why); };
  const picker = "chat-model-picker";
  const native = (id, name, more) => menuKit.row(id, name, { engine: "harness", model: "lane:" + id }, more);
  const menu = { accounts: [menuKit.account("google", "Google", ["harness", "Eva Native"], [
    native("deep", "Demo Deep", { efforts: ["low", "medium", "high", "xhigh"], default_effort: "medium" }),
    native("own", "Demo Own", { efforts: ["low", "high"], default_effort: "" }),
    native("flat", "Demo Flat"),
  ])] };
  window.fetch = async (target, options = {}) => menuKit.answer(menu, new URL(target.url || target, location.href), options) || original.call(window, target, options);
  const slider = () => $(".box-slider-input"), title = () => $(".box-level-name").textContent;
  const press = (key, times = 1) => { for (let n = 0; n < times; n++) slider().dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true })); };
  const move = (to) => { slider().value = String(to); for (const type of ["input", "change"]) slider().dispatchEvent(new Event(type, { bubbles: true })); };
  const open = async () => { $("#" + picker).click(); await boxKit.until(slider, "no slider"); };
  try {
    location.hash = "#/";
    await boxKit.until(() => $("#" + picker + ":enabled"), "Chat");
    await menuKit.pick(picker, "Demo Deep");
    await boxKit.until(() => menuKit.shown(picker) === "Demo Deep · Medium", "the button: " + menuKit.shown(picker));

    const input = $("#chat-input");
    input.value = "A draft";
    input.dispatchEvent(new Event("input", { bubbles: true }));
    await open();
    const card = $("#" + picker + "-card"), box = $(".chat-composer").getBoundingClientRect(), at = card.getBoundingClientRect();
    check(card.querySelectorAll(".box-slider-dots i").length === 4 && slider().min === "0" && slider().max === "3", "one stop for each level");
    check(slider().type === "range" && slider().getAttribute("aria-label") === "Level" && slider().getAttribute("aria-valuetext") === "Medium", "what a screen reader hears");
    check(document.activeElement === slider() && title() === "Medium" && !$(".box-level-reset:not([hidden])"), "the usual level has no way back");
    check(at.left >= -1 && at.right <= innerWidth + 1 && at.bottom <= innerHeight + 1, "the panel is outside the screen");
    if (innerWidth > 720) check(at.bottom <= box.top + 1, "the panel covers the text");
    else check(slider().getBoundingClientRect().height >= 44 && $(".box-level-model").getBoundingClientRect().height >= 44, "too small to tap");

    move(3);
    check(title() === "Extra high" && slider().getAttribute("aria-valuetext") === "Extra high", "the title follows at once");
    await boxKit.until(() => menuKit.shown(picker) === "Demo Deep · Extra high", "the level is not used: " + menuKit.shown(picker));
    check($("#" + picker + "-card") && $("#chat-input").value === "A draft", "the panel closed or the draft changed");
    const back = $(".box-level-reset");
    check(!back.hidden && back.getAttribute("aria-label") === "Back to the usual level, Medium", "the way back: " + back.getAttribute("aria-label"));
    back.click();
    await boxKit.until(() => menuKit.shown(picker) === "Demo Deep · Medium" && $(".box-level-reset").hidden, "not back at the usual level");
    check(document.activeElement === slider(), "the keyboard lost its place");
    press("Escape");
    check(!slider() && document.activeElement === $("#" + picker), "Escape closes the panel and goes back to the button");

    // The menu of models knows the level, and a level that is chosen there stands in the panel.
    await menuKit.level(picker, "Demo Deep", "Low");
    await boxKit.until(() => menuKit.shown(picker) === "Demo Deep · Low", "the level of the menu");
    await open();
    check(title() === "Low" && slider().value === "0", "the panel shows another level: " + title());
    press("Escape");

    // A model that does not say its usual level: the slider says so, and no level is made up.
    await menuKit.pick(picker, "Demo Own");
    await boxKit.until(() => menuKit.shown(picker).startsWith("Demo Own"), "the second model");
    await open();
    check(title() === "Its own level" && slider().classList.contains("is-unset") && slider().max === "1", "a level was made up: " + title());
    press("Escape");

    // Without levels there is no slider: the button opens the menu.
    await menuKit.pick(picker, "Demo Flat");
    await boxKit.until(() => menuKit.shown(picker) === "Demo Flat", "the third model");
    $("#" + picker).click();
    await boxKit.until(() => menuKit.menu(picker), "the menu does not open at once");
    check(!slider(), "a slider without levels");
    $("#" + picker).click();
    return "ok";
  } catch (e) {
    return e.message;
  } finally {
    window.fetch = original;
  }
})();
