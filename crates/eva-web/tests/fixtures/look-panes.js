// One step at one width. The page stays the same between the steps.
const host = q("#view-host"), input = () => q("#chat-input"), list = () => q("#rail");
const toggle = (name) => q(name === "overview" ? "[data-tool=overview]" : document.body.dataset.rail === "away" ? "#chat-threads-btn" : "#rail-collapse-btn").click();
const is = (list, overview) => wait(() => document.body.dataset.rail === list && host.dataset.overview === overview, "list " + list + ", overview " + overview)
  .catch((error) => { throw new Error(`${error.message}, now ${document.body.dataset.rail} and ${host.dataset.overview} in ${host.clientWidth}px`); });
const calm = () => {
  check(document.documentElement.scrollWidth <= innerWidth, "the page scrolls sideways");
  const pane = q(".chat-view").getBoundingClientRect();
  const box = q(".chat-composer").getBoundingClientRect();
  const send = q("#chat-send-btn").getBoundingClientRect();
  const left = box.left - pane.left, right = pane.right - box.right;
  check(left >= 0 && Math.abs(left - right) <= 1, "uneven composer margins " + left + " and " + right);
  check(send.width > 0 && send.left >= box.left && send.right <= Math.min(innerWidth, box.right), "Send is clipped");
  check(input().value === "Unsent words", "the draft was lost: " + input().value);
};

if (step === "start") {
  await is("in", "hidden");
  input().value = "Unsent words";
  input().dispatchEvent(new Event("input", { bubbles: true }));
  calm();
  toggle("overview");
  await is("in", "inline");
  check(q(".chat-view").getBoundingClientRect().width >= 500, "the conversation has no room");
  // The keys do the same as the buttons.
  press("b", { code: "KeyB", ctrlKey: true }, document.body);
  await is("away", "inline");
  check(!seen(list()), "the hidden list is still seen");
  calm();
  press("b", { code: "KeyB", ctrlKey: true }, document.body);
  await is("in", "inline");
} else if (step === "laptop") {
  await is("in", "hidden");
} else if (step === "narrow") {
  // Nobody closed anything. Both had to go, the overview first.
  await is("away", "hidden");
  toggle("list");
  await is("over", "hidden");
  check(seen(list()), "the list does not lie over the conversation");
  press("Escape", {}, document.body);
  await is("away", "hidden");
  toggle("list");
  await is("over", "hidden");
  q(".chat-view").dispatchEvent(new PointerEvent("pointerdown", { bubbles: true }));
  await is("away", "hidden");
} else if (step === "phone") {
  await is("away", "hidden");
  check(seen(q("#chat-threads-btn")), "no way to the chats on a phone");
} else if (step === "narrow again") {
  await is("away", "hidden");
} else {
  // There is room again, and what was wanted at this width is back without a click.
  await is("in", "inline");
  toggle("overview");
  await is("in", "hidden");
  const saved = JSON.parse(localStorage.getItem("eva.studio.panes"));
  check(saved.wide.overview === false && !saved.narrow, "a choice of the window was saved as one of the person");
}
await frame();
calm();
return "ok";
