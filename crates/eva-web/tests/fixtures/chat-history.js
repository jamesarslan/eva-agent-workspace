(async () => {
  const { buildThreadsPanelContent } = await import("/ui/view-chat.js");
  const check = (v, msg) => { if (!v) throw new Error(msg); };
  const host = document.createElement("section");
  host.style.width = "218px";
  document.body.append(host);
  const q = sel => host.querySelector(sel);
  const count = sel => host.querySelectorAll(sel).length;
  const projects = [{ id: "p", name: "Gallery", folder: "/home/user/Gallery" }];
  const threads = Array.from({ length: 10 }, (_, n) =>
    ({ id: "t" + n, title: n < 9 ? "Thread " + n : "Marble", project_id: n === 9 ? "p" : "" }));
  const render = items => host.replaceChildren(buildThreadsPanelContent({
    projects, threads: items, idPrefix: "history-test", activeThreadId: "t9",
    onSelectThread: () => { throw new Error("opened a chat when pinning"); },
  }));
  const search = text => {
    const field = q(".chat-history-filter");
    field.value = text;
    field.dispatchEvent(new Event("input", { bubbles: true }));
  };
  const pin = () => q('[data-pin-thread="t9"]');
  render([]);
  check(q(".proj-group")?.innerText.includes("Gallery"), "empty project disappeared");
  render(threads);
  check(count(".chat-thread-item") === 10, "duplicate history");
  pin().click();
  check(pin().closest(".chat-pinned-box") && pin().title === "Unpin chat", "pin not moved");
  check(document.activeElement === pin(), "lost focus while pinning");
  check(count(".chat-thread-item") === 10 && q(".chat-pinned-box").innerText.includes("Gallery"), "lost project");
  render(threads);
  check(pin().closest(".chat-pinned-box"), "lost pin after re-render");
  search("thread");
  check(q(".chat-pinned-box").hidden && pin().closest(".chat-thread-row").hidden, "orphan pin");
  search("marble");
  check(!q(".chat-pinned-box").hidden && count(".chat-thread-item:not([hidden])") === 1, "wrong matches");
  pin().click();
  check(pin().closest(".proj-group") && !pin().closest("details").hidden, "pin failed to return");
  check(!q(".chat-pinned-box") && q(".chat-history-filter").value === "marble", "lost filter");
  search("");
  q("details").open = false;
  search("marble");
  check(q("details").open, "search did not expand folders");
  search("nothing here");
  check(!q(".chat-history-nomatch").hidden && count(".chat-history-nomatch") === 1, "wrong empty result");
  search("");
  check(!q("details").open && count(".chat-thread-item:not([hidden])") === 10, "lost previous collapse");
  host.remove();
  return "ok";
})()
