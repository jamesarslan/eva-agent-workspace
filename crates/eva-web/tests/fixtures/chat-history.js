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
    dots: [{id:"eva",name:"Eva"}, {id:"helper",name:"Helper"}],
    onSelectDot: id => check(id === "helper","incorrect assistant"),
    onSelectThread: () => { throw new Error("opened a chat when pinning"); },
  }));
  const search = text => {
    const field = q(".chat-history-filter");
    field.value = text;
    field.dispatchEvent(new Event("input", { bubbles: true }));
  };
  const pin = () => q('[data-pin-thread="t9"]');
  render([]);
  const switcher = q("details.chat-agent-box");
  check(!switcher.open && q(".chat-assistant-current")?.innerText.includes("Eva"), "assistant not identified");
  q(".chat-assistant-current").click();
  check(switcher.open && q(".chat-agent-list").innerText.includes("Helper"), "assistant list unavailable");
  q(".chat-agent-item:last-child").click();
  check(!switcher.open, "assistant picker still open");
  check(q(".proj-group")?.innerText.includes("Gallery"), "empty project disappeared");
  projects.push(...Array.from({ length: 10 }, (_, n) =>
    ({ id: "p_" + n, name: "Library " + n, folder: "/home/user/sketches/" + n })));
  render([]);
  search("SKETCHES/5");
  check(!q(".chat-project-chats-group").hidden && !q('[data-group="p_5"]').hidden &&
    count(".proj-group:not([hidden])") === 1 && q(".chat-history-nomatch").hidden, "empty folder path not searchable");
  search("library 6");
  check(!q('[data-group="p_6"]').hidden && q('[data-group="p_5"]').hidden, "folder name not searchable");
  projects.length = 1;
  render(threads);
  check(count(".chat-thread-item") === 10, "duplicate history");
  pin().click();
  check(pin().closest(".chat-pinned-box") && pin().title === "Unpin chat", "pin not moved");
  check(document.activeElement === pin(), "lost focus while pinning");
  search("gallery");
  check(!q(".chat-pinned-box").hidden && count(".chat-thread-item:not([hidden])") === 1, "pinned project not searchable");
  search("");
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
  q(".chat-project-chats-group").open = false;
  search("marble");
  check(q(".chat-project-chats-group").open, "search did not expand folders");
  search("nothing here");
  check(!q(".chat-history-nomatch").hidden && count(".chat-history-nomatch") === 1, "wrong empty result");
  search("");
  check(!q(".chat-project-chats-group").open && count(".chat-thread-item:not([hidden])") === 10, "lost previous collapse");
  host.remove();
  return "ok";
})()
