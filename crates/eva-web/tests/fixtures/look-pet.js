// Synthetic pointers cannot be captured, so the capture itself is left out.
const pet = await wait(() => q(".pet"), "companion"), home = q(".pet-home");
home.setPointerCapture = () => {};
const saved = () => JSON.parse(localStorage.getItem("eva.studio.pet") || "{}");
const point = (type, x, y) => home.dispatchEvent(new PointerEvent(type, { pointerId: 7, button: 0, clientX: x, clientY: y, bubbles: true }));
const whole = () => home.contains(q(".pet-breath")) && !q(".pet-air") && !("held" in pet.dataset);
const inTab = (hidden) => {
  if (hidden) Object.defineProperty(document, "hidden", { value: true, configurable: true });
  else delete document.hidden;
  document.dispatchEvent(new Event("visibilitychange"));
};
// Everything under a visible floating companion that a person may want to read or use.
const under = () => {
  const box = pet.getBoundingClientRect();
  if (pet.dataset.place !== "float" || "away" in pet.dataset) return "";
  for (let y = 1; y < 10; y++) for (let x = 1; x < 10; x++) {
    const at = [box.left + box.width * x / 10, box.top + box.height * y / 10];
    const hit = document.elementsFromPoint(...at).find((n) => !pet.contains(n));
    if (hit?.closest("a,button,input,textarea,select,.chat-composer")) return hit.closest("a,button,input,textarea,select,.chat-composer").className;
    for (const text of hit?.childNodes || []) {
      if (text.nodeType !== 3 || !text.data.trim()) continue;
      const range = document.createRange();
      range.selectNodeContents(text);
      if ([...range.getClientRects()].some((r) => at[0] > r.left && at[0] < r.right && at[1] > r.top && at[1] < r.bottom)) return text.data.trim();
    }
  }
  return "";
};
const grab = () => {
  const box = home.getBoundingClientRect(), x = box.left + 20, y = box.top + 20;
  point("pointerdown", x, y);
  point("pointermove", x + 60, y - 60);
  check(q(".pet-air") && "held" in pet.dataset, "did not pick it up");
  return [x + 60, y - 60];
};

// The browser can end a drag on its own. It goes back whole, and the saved place stays.
for (const end of ["pointercancel", "lostpointercapture"]) {
  grab();
  point(end, 5, 5);
  check(whole() && !saved().place, end + " was taken for a choice of place");
}
grab();
window.dispatchEvent(new Event("blur"));
check(whole(), "still in the air after the window lost focus");
grab();
inTab(true);
check(whole(), "still in the air in a hidden tab");
inTab(false);
grab();
location.hash = "#/settings";
await wait(whole, "the companion after a page change");
location.hash = "#/";
await wait(() => q("#chat-input"), "Chat again");

// A real drop still works after all of that, and a second grab in flight leaves no copy behind.
const middle = q("#view-host").getBoundingClientRect();
grab();
point("pointermove", middle.right - 30, middle.bottom - 200);
point("pointerup", middle.right - 30, middle.bottom - 200);
check(saved().place === "float" && saved().corner === "br", "the drop was not saved");
grab();
point("pointercancel", 0, 0);
await pause(1200);
check(whole() && all(".pet-breath").length === 1, "two companions, or none");

// Words may move under it. It is gone before the next picture and finds another place.
const host = q("#view-host");
for (const top of [0, 120, 260, 9999]) {
  host.scrollTop = top;
  host.dispatchEvent(new Event("scroll"));
  await frame(); await frame();
  check(!under(), "it covers " + under());
}
await wait(() => pet.dataset.place === "dock" || !("away" in pet.dataset), "a new place");
check(!under(), "it settled on " + under());

// A panel that opens never ends up in front of it, and it never stands on the panel's words.
const toggle = q('.chat-space-title [data-tool="overview"]');
if (toggle && seen(toggle)) {
  toggle.click();
  await wait(() => q(".agent-dock .agent-overview"), "Overview");
  await pause(900);
  check(!under(), "with Overview open it covers " + under());
  if (pet.dataset.place === "float" && !("away" in pet.dataset)) {
    const box = pet.getBoundingClientRect();
    check(pet.contains(document.elementFromPoint(box.left + box.width / 2, box.top + box.height / 2)), "it went behind Overview");
  }
  q('.agent-dock [aria-label="Close agent workspace"]').click();
}

// It keeps quiet while the person writes.
const { activity } = await import("/ui/pet.js");
const input = q("#chat-input");
input.value = "A sentence";
input.dispatchEvent(new Event("input", { bubbles: true }));
location.hash = "#/today";
await wait(() => !q("#chat-input"), "Today");
activity("done");
check(!q(".pet-says")?.checkVisibility(), "it spoke while the person was writing");
return "ok";
