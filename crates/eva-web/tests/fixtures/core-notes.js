// Core notes, note edits and the choice between two similar notes, against the
// loopback preview's own routes.
(async () => {
  const $ = (s) => document.querySelector(s);
  const check = (v, why) => { if (!v) throw new Error(innerWidth + "px: " + why); };
  const wait = async (probe, why) => {
    const end = performance.now() + 5500;
    while (!probe()) {
      check(performance.now() < end, why);
      await new Promise(resolve => requestAnimationFrame(resolve));
    }
    return probe();
  };
  const button = (root, text) => [...(root?.querySelectorAll("button") || [])].find(b => b.textContent === text && !b.disabled);
  const press = async (root, text) => (await wait(() => button(root(), text), "missing button " + text)).click();
  const type = (node, value) => { node.value = value; node.dispatchEvent(new Event("input", { bubbles: true })); };
  const core = () => $("#memory-core");
  const card = (key) => $('[data-core-note="' + key + '"]');
  const says = (text) => wait(() => core().innerText.includes(text), "expected " + text);
  try {
    location.hash = "#/settings";
    (await wait(() => $("#settings-cat-memory"), "Settings")).click();
    await wait(core, "core notes section");
    check(!core().open, "core notes should start closed");
    // Settings draws again whenever something it shows changes, also right after a click.
    const first = core();
    first.querySelector("summary").click();
    window.dispatchEvent(new HashChangeEvent("hashchange"));
    await wait(() => !first.isConnected, "Settings was not drawn again");
    await wait(() => card("releases"), "core notes did not load");
    check(core().innerText.includes("Rule") && card("reply style").innerText.includes("Saved by an agent"), "type or author missing");

    await press(() => card("reply style"), "Edit");
    const text = await wait(() => core().querySelector("textarea"), "editor");
    check(core().querySelector("form input").disabled, "the name of a saved note stays");
    type(text, "Result first, then two reasons.");
    await press(core, "Save note");
    // Also while a note is being saved.
    window.dispatchEvent(new HashChangeEvent("hashchange"));
    await says("Note saved.");
    await wait(() => card("reply style")?.innerText.includes("two reasons"), "edit not shown");
    await press(core, "Undo");
    await says("Change undone.");
    check(card("reply style").innerText.includes("Short answers"), "undo did not restore the text");

    await press(() => card("releases"), "Delete");
    await press(() => card("releases"), "Delete note");
    await says("Note deleted.");
    check(!card("releases"), "deleted note still listed");
    await press(core, "Undo");
    await wait(() => card("releases"), "deleted note did not come back");

    await press(core, "Add note for every chat");
    type(core().querySelector("form input"), "login");
    type(core().querySelector("textarea"), "sk-1234567890abcdefghijklmnop");
    await press(core, "Save note");
    await says("Remove secrets");
    check(!card("login"), "a secret was saved");
    await press(core, "Cancel");

    // A second note with the same name never replaces the first one unasked.
    await press(core, "Add note for every chat");
    type(core().querySelector("form input"), "releases");
    type(core().querySelector("textarea"), "Publish on Monday.");
    await press(core, "Save note");
    await says("A note with this name exists. Save to replace it.");
    check(card("releases").innerText.includes("Never publish"), "a note was replaced without asking");
    await press(core, "Save note");
    await says("Note saved.");
    check(card("releases").innerText.includes("Publish on Monday."), "the note was not replaced");
    await press(core, "Undo");
    await says("Change undone.");
    check(core().scrollWidth <= core().clientWidth + 1, "core notes overflow");

    // Two notes about the same thing. The person decides which one Eva uses.
    const panel = () => $("#settings-memory-panel");
    const form = () => $("#memory-compose form");
    const add = async (body) => {
      const box = await wait(() => $("#memory-compose"), "note editor");
      if (!box.open) box.querySelector("summary").click();
      await wait(() => !form().querySelector("textarea").disabled, "editor busy");
      type(form().querySelector("input"), "Export format");
      type(form().querySelector("textarea"), body);
      form().requestSubmit();
      await wait(() => [...document.querySelectorAll(".memory-entry-body")].some(n => n.textContent === body), "note not saved: " + body);
    };
    const entry = (body) => [...document.querySelectorAll(".memory-entries-list article")].find(n => n.innerText.includes(body));
    await add("Use CSV.");
    check(!$(".memory-similar"), "a first note has nothing to replace");
    await add("Use JSON.");
    await wait(() => $(".memory-similar")?.innerText.includes("Use CSV."), "similar note not offered");
    await press(() => $(".memory-similar"), "Replace this note");
    await wait(() => entry("Use CSV.")?.innerText.includes("A newer one replaced it") && !$(".memory-similar"), "replaced note not marked");
    await press(() => entry("Use CSV."), "Use again");
    await wait(() => entry("Use CSV.") && !entry("Use CSV.").innerText.includes("replaced"), "note did not come back");
    await press(() => entry("Use JSON."), "Edit");
    const area = await wait(() => $(".memory-entries-list form textarea"), "note edit form");
    type(area, "Use JSON lines.");
    await press(() => $(".memory-entries-list form"), "Save changes");
    await wait(() => entry("Use JSON lines."), "edited note not shown");
    check(panel().scrollWidth <= panel().clientWidth + 1, "memory panel overflow");
    for (const body of ["Use CSV.", "Use JSON lines."]) {
      await press(() => entry(body), "Delete");
      await press(() => entry(body), "Delete note");
      await wait(() => !entry(body), "note not deleted");
    }
    return "ok";
  } finally {
    location.hash = "#/settings";
  }
})()
