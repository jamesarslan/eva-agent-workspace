// Long multiline plain-text paste, caret/undo/scroll preservation, IME guard, and failure recovery.
(async () => {
  const q = (s) => document.querySelector(s);
  const check = (ok, why) => { if (!ok) throw new Error(innerWidth + "px: " + why); };
  const frame = () => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
  const wait = boxKit.until;
  const box = (el) => el.getBoundingClientRect();
  const original = window.fetch;
  const sse = (name, data) => "event: " + name + "\ndata: " + JSON.stringify(data) + "\n\n";
  let posts = 0;
  window.fetch = async (target, options = {}) => {
    const url = new URL(target, location.href);
    if (/\/chat\/(routed\/)?stream$/.test(url.pathname)) {
      posts += 1;
      return new Response(sse("error", { code: "disk_full", error: "The disk is full. Free some space." }),
        { headers: { "content-type": "text/event-stream" } });
    }
    return original.call(window, target, options);
  };

  try {
    await wait(() => q("#chat-input") && q("#chat-send-btn") && !q("#chat-send-btn").disabled, "chat composer ready");

    // Long multiline plain-text paste stays native (editable, selectable, undoable) and keeps controls reachable.
    const longDraft = "  Leading note on line 1\n" +
      Array.from({ length: 30 }, (_, i) => "Line " + (i + 2) + ": sample synthetic requirement for composer scroll checks.").join("\n");
    const input = q("#chat-input");
    input.focus();
    const plainDt = new DataTransfer();
    plainDt.setData("text/plain", longDraft);
    const pasteEv = new ClipboardEvent("paste", { clipboardData: plainDt, bubbles: true, cancelable: true });
    check(input.dispatchEvent(pasteEv) && !pasteEv.defaultPrevented, "plain multiline paste was intercepted");
    document.execCommand("insertText", false, longDraft);
    await frame();
    check(input.value === longDraft, "long paste altered text");
    check(input.scrollHeight > input.clientHeight + 40, "long paste did not scroll inside textarea");
    check(box(q("#chat-send-btn")).bottom <= innerHeight + 1, "long paste pushed Send off screen");
    document.execCommand("undo");
    await frame();
    check(input.value === "", "native undo failed after long plain paste");
    document.execCommand("insertText", false, longDraft);
    await frame();

    // Selection direction and inner textarea scroll survive a background re-render while focused.
    input.setSelectionRange(12, 68, "backward");
    input.scrollTop = 48;
    const savedScroll = input.scrollTop;
    window.dispatchEvent(new Event("eva:chat-result"));
    await wait(() => q("#chat-input") && q("#chat-input") !== input, "background re-render did not run");
    const afterRefresh = q("#chat-input");
    check(document.activeElement === afterRefresh && afterRefresh.value === longDraft, "refresh lost focus or long draft");
    check(afterRefresh.selectionStart === 12 && afterRefresh.selectionEnd === 68 &&
      afterRefresh.selectionDirection === "backward", "refresh lost selection or direction");
    check(Math.abs(afterRefresh.scrollTop - savedScroll) < 6, "refresh reset textarea scroll: " + afterRefresh.scrollTop);

    // The fallback on browsers without field-sizing uses rows and keeps the same scroll position.
    const supports = CSS.supports;
    try {
      CSS.supports = (property, value) => property !== "field-sizing" && supports.call(CSS, property, value);
      afterRefresh.dispatchEvent(new Event("input", { bubbles: true }));
      check(afterRefresh.rows > 1 && !afterRefresh.hasAttribute("style"), "fallback did not grow by rows");
      check(Math.abs(afterRefresh.scrollTop - savedScroll) < 6, "fallback jumped inside the draft");
    } finally { CSS.supports = supports; }

    // Shift+Enter and IME composition never send.
    const fireKey = (init, keyCode) => {
      const ev = new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true, ...init });
      if (keyCode !== undefined) Object.defineProperty(ev, "keyCode", { value: keyCode });
      afterRefresh.dispatchEvent(ev);
      return ev;
    };
    check(!fireKey({ shiftKey: true }).defaultPrevented, "Shift+Enter was prevented");
    check(!fireKey({ isComposing: true }).defaultPrevented, "isComposing Enter was prevented");
    check(!fireKey({}, 229).defaultPrevented, "IME keyCode 229 Enter was prevented");
    afterRefresh.dispatchEvent(new CompositionEvent("compositionstart", { bubbles: true }));
    check(!fireKey({}).defaultPrevented, "Enter during compositionstart was prevented");
    afterRefresh.dispatchEvent(new CompositionEvent("compositionend", { bubbles: true }));
    check(posts === 0, "non-send Enter keys dispatched a message");

    // A refused send restores the indented draft with its caret at the end.
    q("#chat-input").focus();
    q("#chat-input").dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
    await wait(() => q(".chat-send-issue")?.textContent.includes("disk is full") && q("#chat-input").value === longDraft, "refused draft not restored verbatim");
    check(q("#chat-input").selectionStart === longDraft.length, "restored draft did not place caret at end");
    check(box(q("#chat-send-btn")).bottom <= innerHeight + 1, "restored draft pushed Send off screen");

    return "ok";
  } finally {
    window.fetch = original;
  }
})()
