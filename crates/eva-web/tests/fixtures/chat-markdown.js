(async () => {
  const { renderMarkdown } = await import("/ui/markdown.js");
  const check = (ok, message) => { if (!ok) throw Error(message); };
  const draw = (text, options = { breaks: true }) => {
    const box = document.createElement("div");
    box.append(renderMarkdown(text, options));
    return box;
  };

  let box = draw("a\nb\nc");
  check(box.querySelectorAll("p").length === 1 && box.querySelectorAll("br").length === 2, "line breaks");
  check(!draw("a\nb", {}).querySelector("br"), "wrapped files keep their paragraphs");
  check(draw("**bold\nacross lines**").querySelector("strong br"), "bold across a line break");

  box = draw("1. Fruit\n   - Apple\n     - Green\n   - Pear\n2. Bread\n\n   Fresh only.\n\n3. Milk\n- Loose");
  const top = box.querySelector("ol");
  check(box.children.length === 2 && top.children.length === 3, "one numbered list and one plain list");
  check(top.children[0].querySelector(":scope > ul > li > ul > li")?.textContent === "Green", "nesting follows indentation");
  check(top.children[0].firstChild.textContent === "Fruit", "item text");
  check(top.children[1].querySelector("p")?.textContent === "Fresh only.", "paragraph inside an item");
  box = draw("2. Run it\n  ```sh\n  ls\n    -a\n  ```\n3. Done");
  check(box.querySelector("ol").start === 2 && box.querySelector("li pre code").textContent === "ls\n  -a", "code inside an item");
  check(draw("- one\ntwo").querySelector("li br"), "text that continues an item");

  box = draw("- [ ] Todo\n- [x] Done **now**\n- plain");
  const boxes = [...box.querySelectorAll("input[type=checkbox]")];
  check(boxes.length === 2 && boxes.every((b) => b.disabled) && !boxes[0].checked && boxes[1].checked, "task list");
  check(box.querySelectorAll("li")[1].textContent === "Done now", "task text");

  box = draw("See https://example.com/a_(b)?q=1&r=2, (https://example.com/c). <https://example.com/d> and nohttps://example.com `https://example.com/e`");
  const links = [...box.querySelectorAll("a")].map((a) => a.getAttribute("href"));
  check(JSON.stringify(links) === JSON.stringify(["https://example.com/a_(b)?q=1&r=2", "https://example.com/c", "https://example.com/d"]), "bare links " + links);
  check([...box.querySelectorAll("a")].every((a) => a.target === "_blank" && a.rel.includes("noopener")), "links open safely");
  box = draw('[https://example.com](https://example.com/x "Title") [page](#/settings/models) [no](javascript:alert(1)) [no](//example.com)');
  check(box.querySelectorAll("a").length === 2 && !box.querySelector("a a"), "one link per label");
  check(box.querySelectorAll("a")[1].getAttribute("href") === "#/settings/models" && !box.querySelectorAll("a")[1].target, "links to Eva's own pages stay in this tab");

  box = draw("| Name | Cost |\n|-|-:|\n| a \\| b | `x|y` |\n| only one |");
  const rows = box.querySelectorAll("tbody tr");
  check(rows.length === 2 && rows[0].children[0].textContent === "a | b" && rows[0].children[1].textContent === "x|y", "table cells");
  check(rows[1].children.length === 2 && box.querySelectorAll(".is-end").length === 3, "short rows and number columns");
  check(!draw("a | b\nplain - text").querySelector("table"), "prose with a bar is not a table");

  box = draw("```c++\nint a;\n```\n~~~\n```\n~~~\n````md\n```js\nx\n```\n````");
  const codes = [...box.querySelectorAll(".md-code")];
  check(codes.length === 3 && codes[0].querySelector(".md-code-lang").textContent === "c++", "code language");
  check(codes[2].querySelector("code").textContent === "```js\nx\n```", "code inside a longer fence");
  check(codes.every((c) => c.querySelector("button[data-copy-code]")), "copy button");
  check(draw("```js\nhalf").querySelector("code").textContent === "half", "a block that is still arriving");

  check(draw("snake_case_name and _soft_ and ***both***").innerHTML === '<p class="md-p">snake_case_name and <em>soft</em> and <strong><em>both</em></strong></p>', "emphasis");
  draw("> ".repeat(4000) + "deep");
  draw("- ".repeat(4000) + "deep");

  // The button copies exactly the code. The page may not own a clipboard, so catch the call.
  let copied = "";
  Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText: async (t) => { copied = t; } } });
  await import("/ui/chat-actions.js");
  document.body.append(box);
  codes[0].querySelector("button").click();
  await new Promise((done) => setTimeout(done, 20));
  check(copied === "int a;" && codes[0].querySelector("button").textContent === "Copied", "copy code");
  box.remove();
  return "ok";
})()
