// The search of the documentation, and small helps for reading. Every page works without it.
const evaSmall = new Set("a an and are as at be by can do does for from he her how i in is it me my of on or she so that the there this to was what when where which who why will with you your".split(" "));

// The same split as in crates/xtask/src/docs_site/search.rs.
function evaWords(text) {
  return (text.toLowerCase().match(/[\p{Alphabetic}\p{N}-]+/gu) || []).flatMap(piece => {
    const parts = piece.split("-").filter(Boolean);
    return piece.startsWith("--") && parts.length ? ["--" + parts.join("-"), ...parts] : parts;
  });
}

function evaRank(index, query) {
  let asked = evaWords(query).filter((word, i, all) => all.indexOf(word) === i);
  // An option is looked for as a whole.
  const options = asked.filter(word => word.startsWith("--"));
  asked = asked.filter(word => !options.some(option => option.slice(2).split("-").includes(word)));
  if (asked.some(word => !evaSmall.has(word))) asked = asked.filter(word => !evaSmall.has(word));
  if (!asked.length) return [];
  // "models" also finds "model": a word is looked for by its beginning.
  const roots = asked.map(word => word.length < 4 ? word
    : /ies$/.test(word) ? word.slice(0, -3)
    : /(ch|sh|ss|x)es$/.test(word) ? word.slice(0, -2)
    : /[^s]s$/.test(word) ? word.slice(0, -1)
    : word.length > 5 ? word.replace(/(ing|ed)$/, "") : word);
  // One letter or digit, as in "exit code 6", has to stand alone.
  const begins = (word, root) => root.length > 1 ? word.startsWith(root) : word === root;
  const best = (words, i, inside) => words.reduce((most, word) =>
    word === asked[i] || word === roots[i] ? 1
      : begins(word, roots[i]) ? Math.max(most, .65)
      : inside && roots[i].length > 2 && word.includes(roots[i]) ? Math.max(most, .5) : most, 0);
  const pages = index.pages.map(([address, title, , , label, line]) => {
    const [own, more] = [evaWords(title + " " + address + " " + label), evaWords(line)];
    return asked.map((_, i) => Math.max(best(own, i, true), .5 * best(more, i)));
  });
  const texts = asked.map(() => new Map());
  for (const [word, steps] of Object.entries(index.words)) {
    roots.forEach((root, i) => {
      if (!begins(word, root)) return;
      const worth = word === asked[i] || word === root ? 1 : .5;
      let place = 0;
      for (const step of steps) {
        place += step;
        texts[i].set(place, Math.max(worth, texts[i].get(place) || 0));
      }
    });
  }
  const phrase = evaWords(query).join(" ");
  const found = [];
  index.sections.forEach(([page, , heading], place) => {
    const name = evaWords(heading || index.pages[page][1]);
    let score = 0, all = 0;
    asked.forEach((_, i) => {
      const worth = 10 * (heading ? best(name, i) : pages[page][i]) + 6 * pages[page][i] + 3 * (texts[i].get(place) || 0);
      if (worth) all += 1;
      score += worth;
    });
    if (!all) return;
    if (name.join(" ").includes(phrase)) score += 6;
    // Of equal sections, the top of the page comes first.
    if (!heading) score += 4;
    found.push({place, page, all, score: score * index.pages[page][3] * (all / asked.length) ** 2});
  });
  // Sections with every word go first; without one, those with the most.
  const most = Math.max(0, ...found.map(hit => hit.all));
  const shown = new Map();
  return found
    .filter(hit => hit.all === most)
    .sort((a, b) => b.score - a.score || a.place - b.place)
    .filter(hit => {
      shown.set(hit.page, (shown.get(hit.page) || 0) + 1);
      return shown.get(hit.page) <= 3;
    })
    .slice(0, 12)
    .map(hit => {
      const [address, title, group] = index.pages[hit.page];
      const [, id, heading, text] = index.sections[hit.place];
      return {address: address + "/" + (id ? "#" + id : ""), title, group, heading, text, roots};
    });
}

if (typeof document !== "undefined") (() => {
  const top = new URL("docs/", document.currentScript.src);
  const make = (tag, set = {}, ...inside) => {
    const node = document.createElement(tag);
    for (const [name, value] of Object.entries(set)) node.setAttribute(name, value);
    node.append(...inside);
    return node;
  };

  // Words that were found stand out. Text stays text.
  function marked(text, roots) {
    const parts = text.split(/([\p{Alphabetic}\p{N}]+)/u);
    return parts.map(part => roots.some(root => root.length > 1 ? part.toLowerCase().startsWith(root) : part.toLowerCase() === root) ? make("mark", {}, part) : part);
  }

  const input = make("input", {type: "text", role: "combobox", "aria-label": "Search the documentation", "aria-expanded": "false", "aria-controls": "eva-hits", "aria-autocomplete": "list", placeholder: "Search the documentation", autocomplete: "off", autocapitalize: "off", spellcheck: "false", enterkeyhint: "go"});
  const close = make("button", {type: "button"}, "Close");
  const say = make("p", {role: "status"});
  const hits = make("div", {role: "listbox", id: "eva-hits", class: "hits", "aria-label": "Results"});
  const box = make("dialog", {class: "search", id: "eva-search", "aria-label": "Search"}, make("div", {}, input, close), say, hits);
  let index = null, chosen = -1;

  function choose(next) {
    const all = Array.from(hits.children);
    chosen = all.length ? (next + all.length) % all.length : -1;
    all.forEach((hit, i) => hit.setAttribute("aria-selected", String(i === chosen)));
    if (chosen < 0) return input.removeAttribute("aria-activedescendant");
    input.setAttribute("aria-activedescendant", all[chosen].id);
    all[chosen].scrollIntoView({block: "nearest"});
  }

  function show() {
    const query = input.value.trim();
    const found = index && query ? evaRank(index, query) : [];
    hits.replaceChildren(...found.map((hit, i) => make("a",
      {role: "option", id: "eva-hit-" + i, tabindex: "-1", href: new URL(hit.address, top).href},
      make("small", {}, hit.group + (hit.heading ? " › " + hit.title : "")),
      make("b", {}, ...marked(hit.heading || hit.title, hit.roots)),
      ...hit.text ? [make("p", {}, ...marked(hit.text, hit.roots))] : [])));
    input.setAttribute("aria-expanded", String(found.length > 0));
    say.textContent = !query ? "Type what you want to do, or a command."
      : !index ? "Loading …"
      : found.length ? found.length + (found.length === 1 ? " result" : " results")
      : "Nothing found. Try one word of it.";
    choose(0);
  }

  async function open() {
    if (box.open) return;
    if (!box.isConnected) document.body.append(box);
    box.showModal();
    input.select();
    show();
    if (index) return;
    try {
      const answer = await fetch(new URL("search.json", top));
      if (!answer.ok) throw new Error();
      index = await answer.json();
      show();
    } catch {
      say.textContent = "The search could not be loaded. The menu has every page.";
    }
  }

  input.addEventListener("input", show);
  input.addEventListener("keydown", event => {
    if (event.isComposing) return;
    if (event.key === "ArrowDown") choose(chosen + 1);
    else if (event.key === "ArrowUp") choose(chosen - 1);
    else if (event.key === "Enter") hits.children[chosen]?.click();
    else return;
    event.preventDefault();
  });
  hits.addEventListener("click", event => {
    // A heading of this page needs no new page, so the box has to go by itself.
    if (event.target.closest("a") && !event.metaKey && !event.ctrlKey && !event.shiftKey) box.close();
  });
  close.addEventListener("click", () => box.close());
  box.addEventListener("click", event => { if (event.target === box) box.close(); });
  document.addEventListener("keydown", event => {
    const writing = event.target.closest?.("input, textarea, select, [contenteditable]");
    const command = (event.metaKey || event.ctrlKey) && !event.altKey && !event.shiftKey && event.key.toLowerCase() === "k";
    if (command || event.key === "/" && !writing && !event.metaKey && !event.ctrlKey && !event.altKey) {
      event.preventDefault();
      open();
    }
  });

  document.querySelectorAll(".find").forEach(button => {
    button.hidden = false;
    button.addEventListener("click", open);
  });

  // The two folds of a small screen close by Escape, by a tap beside them and after a choice.
  const folds = Array.from(document.querySelectorAll(".fold"));
  const shut = () => folds.filter(fold => fold.open).map(fold => { fold.open = false; return fold; });
  document.addEventListener("keydown", event => {
    if (event.key === "Escape" && !box.open) shut()[0]?.querySelector("summary").focus();
  });
  document.addEventListener("click", event => {
    if (!event.target.closest(".bar") || event.target.closest(".parts a")) shut();
  });

  // The menu starts at this page, without moving the page itself.
  const menu = document.querySelector(".menu");
  const here = menu?.querySelector("[aria-current]");
  if (here) menu.scrollTop = here.getBoundingClientRect().top - menu.getBoundingClientRect().top - menu.clientHeight / 2;

  // Mark the part one reads.
  const contents = document.querySelector(".parts");
  if (contents) {
    const links = Array.from(contents.querySelectorAll("a"));
    const parts = links.map(link => document.getElementById(decodeURIComponent(link.hash.slice(1))));
    contents.classList.toggle("long", links.length > 24);
    let now = -1, waiting = false;
    const mark = () => {
      waiting = false;
      let next = parts.findLastIndex(part => part && part.getBoundingClientRect().top < 130);
      if (scrollY > 0 && scrollY + innerHeight >= document.documentElement.scrollHeight - 2) next = parts.length - 1;
      if (next === now) return;
      links[now]?.removeAttribute("aria-current");
      contents.querySelectorAll(".here").forEach(item => item.classList.remove("here"));
      now = next;
      const link = links[now];
      if (!link) return;
      link.setAttribute("aria-current", "location");
      contents.querySelectorAll(":scope > ul > li").forEach(item => item.classList.toggle("here", item.contains(link)));
      if (contents.scrollHeight > contents.clientHeight) contents.scrollTop = link.offsetTop - contents.clientHeight / 2;
    };
    const soon = () => { if (!waiting) { waiting = true; requestAnimationFrame(mark); } };
    for (const event of ["scroll", "resize", "hashchange"]) window.addEventListener(event, soon, {passive: true});
    mark();
  }

  // What is wider than the page can be moved with the arrow keys.
  const reach = () => document.querySelectorAll(".table, pre.output").forEach(wide => {
    if (wide.scrollWidth <= wide.clientWidth || wide.tabIndex === 0) return;
    wide.tabIndex = 0;
    wide.setAttribute("role", "region");
    wide.setAttribute("aria-label", wide.matches("pre") ? "Output, wider than the page" : "Table, wider than the page");
  });
  window.addEventListener("resize", reach);
  reach();

  // The whole page as Markdown, for one's own agent.
  const copy = document.querySelector(".copy-page");
  if (copy && navigator.clipboard?.writeText) {
    copy.hidden = false;
    copy.setAttribute("aria-live", "polite");
    copy.addEventListener("click", async () => {
      try {
        const answer = await fetch(document.querySelector('link[type="text/markdown"]').href);
        if (!answer.ok) throw new Error();
        await navigator.clipboard.writeText(await answer.text());
        copy.textContent = "Copied";
      } catch {
        copy.textContent = "Open Markdown instead";
      }
      setTimeout(() => { copy.textContent = "Copy page"; }, 2300);
    });
  }
})();
