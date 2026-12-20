const launch = await browserFetch(workPath, {
  method: "POST", headers: { "Content-Type": "application/json" },
  body: JSON.stringify({ project_id: "p_notes", harness: "omp", preset: "fast", trust_mode: "strict", model_connection: "" }),
});
const id = (await launch.json()).session.id;
location.hash = "#/work/s/" + id;
const trigger = "#work-session-model + .custom-select-trigger";
const menu = ".work-session-model .select-popover";
await ready(trigger);
const draft = query("#work-composer-input");
draft.value = "Keep this unsent draft";
draft.dispatchEvent(new Event("input", { bubbles: true }));
const thinking = "#work-session-thinking + .custom-select-trigger";
(await ready(thinking)).click();
(await ready('.select-popover .select-option[data-value="high"]')).click();
(await ready('dialog[data-work-dialog="switch"] .primary')).click();
await waitForState(() => query(".work-destination").textContent.includes("High"), "thinking switch");
const updated = (await (await browserFetch(workPath + "/" + id)).json()).session;
expect(updated.preset === "fast" && updated.model_effort === "high", "lost preset or thinking level");
expect(draft.value === "Keep this unsent draft" && !creates.length && !chatSends, "thinking change sent or cleared the draft");
const target = "openrouter/demo/new:free";
const open = async () => {
  query(trigger).click();
  await ready(menu + ' .select-option[data-value="' + target + '"]');
  const box = query(menu).getBoundingClientRect();
  expect(box.left >= 0 && box.right <= innerWidth && box.bottom <= innerHeight && box.top >= 0,
    "picker out of bounds " + JSON.stringify(box));
};
await open();
const alias = query(menu + " .select-search-input");
alias.value = "deep";
alias.dispatchEvent(new Event("input", { bubbles: true }));
expect(query(menu + " .select-option")?.dataset.value === "openai/gpt-5", "preset name should find its primary model");
choose(menu + " .select-group-filter", "OpenRouter");
const search = query(menu + " .select-search-input");
search.value = "demo free";
search.dispatchEvent(new Event("input", { bubbles: true }));
expect(query(menu + " .select-option")?.dataset.value === target, "filter lost the OpenRouter path");
const key = key => search.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));
key("ArrowDown");
expect(document.activeElement === search, "arrow navigation stole search focus");
key("Enter");
const confirm = 'dialog[data-work-dialog="switch"]';
await ready(confirm);
expect(query(confirm).textContent.includes(target), "review missing model ID");
query(confirm + " .quiet").click();
expect(draft.value === "Keep this unsent draft" && !creates.length && !chatSends, "cancel sent or cleared the draft");
await open();
query(menu + ' .select-option[data-value="' + target + '"]').click();
(await ready(confirm + " .primary")).click();
await waitForState(() => query(".work-destination").textContent.includes(target), "model switch");
const session = (await (await browserFetch(workPath + "/" + id)).json()).session;
expect(session.preset === "fast" && session.model_override === target && session.trust_mode === "strict", "lost preset or trust");
expect(draft.value === "Keep this unsent draft" && !creates.length && !chatSends, "switch sent or cleared the draft");
await open();
query(menu + ' .select-option[data-value="new"]').click();
await ready("#work-launch-prompt");
expect(query("#work-launch-prompt").value === draft.value && query("#work-launch-project").value === "p_notes",
  "new session review lost project or draft");
expect(!creates.length && !chatSends, "review unexpectedly started a session");
