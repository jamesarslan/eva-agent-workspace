// Shared by the checks of files in Chat and Work: what a person drags, pastes and chooses.
const filesKit = {
  one: (s, root = document) => root.querySelector(s),
  all: (s, root = document) => [...root.querySelectorAll(s)],
  check(ok, why) { if (!ok) throw new Error(innerWidth + "px: " + why); },
  async wait(probe, why) {
    // The limit only ends a check that never comes true. A busy computer may take long for one step.
    const end = performance.now() + 30000;
    while (!probe()) {
      if (performance.now() > end) throw new Error(innerWidth + "px: timeout: " + why + "\n" + (document.querySelector("#main")?.innerText || document.body.innerText).slice(0, 900));
      await new Promise((resolve) => setTimeout(resolve, 15));
    }
    return probe();
  },
  pause: (ms) => new Promise((resolve) => setTimeout(resolve, ms)),
  text: (name, words = "plain words") => new File([words], name, { type: "text/plain" }),
  bytes: (name, ...head) => new File([new Uint8Array([...head, 0, 1, 2])], name),
  async picture(name) {
    const canvas = document.createElement("canvas");
    canvas.width = canvas.height = 8;
    canvas.getContext("2d").fillRect(0, 0, 4, 8);
    return new File([await new Promise((done) => canvas.toBlob(done))], name, { type: "image/png" });
  },
  carrying(...things) {
    const data = new DataTransfer();
    for (const thing of things) typeof thing === "string" ? data.setData("text/plain", thing) : data.items.add(thing);
    return data;
  },
  // A drag, a drop or a paste. Says whether the page took it.
  drag: (type, data, at = document.body, more = {}) =>
    !at.dispatchEvent(new DragEvent(type, { dataTransfer: data, bubbles: true, cancelable: true, ...more })),
  paste: (at, data) => !at.dispatchEvent(new ClipboardEvent("paste", { clipboardData: data, bubbles: true, cancelable: true })),
  sheet: () => document.querySelector(".drop-sheet"),
  said: () => filesKit.sheet()?.textContent.trim(),
  key: (key, at = document.body) => at.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true })),
  type(input, words) {
    input.focus();
    input.value = words;
    input.dispatchEvent(new Event("input", { bubbles: true }));
  },
  names: (id) => filesKit.all("#" + id + " .chat-file-name").map((name) => name.textContent).join(),
  refused: (id) => filesKit.all("#" + id + " .is-refused").map((file) => file.textContent.replace(/\s+/g, " ").trim()).join("\n"),
  remove: (name) => document.querySelector(`[aria-label="Remove ${name}"]`).click(),
  // Hold what is sent until it is let go. `sending` has the name of each file that is on its way.
  hold() {
    const { open, send } = XMLHttpRequest.prototype;
    const held = { sending: [], stopped: [], go: [] };
    XMLHttpRequest.prototype.open = function (method, address) { this.file = new URL(address, location.href).searchParams.get("name"); open.call(this, method, address); };
    XMLHttpRequest.prototype.send = function (body) {
      held.sending.push(this.file);
      this.addEventListener("abort", () => held.stopped.push(this.file));
      this.upload.dispatchEvent(new ProgressEvent("progress", { lengthComputable: true, loaded: 1, total: 2 }));
      held.go.push(() => send.call(this, body));
    };
    const { abort } = XMLHttpRequest.prototype;
    // The real one says nothing about a request that never left.
    XMLHttpRequest.prototype.abort = function () { this.dispatchEvent(new ProgressEvent("abort")); };
    held.end = () => Object.assign(XMLHttpRequest.prototype, { open, send, abort });
    return held;
  },
  fits() {
    for (const file of filesKit.all(".box-file")) {
      const { left, right } = file.getBoundingClientRect();
      filesKit.check(left >= 0 && right <= innerWidth + 1, "a file stands outside the screen: " + file.textContent);
    }
  },
};
