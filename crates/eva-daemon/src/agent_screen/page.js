// Runs in its own world, so the page cannot see or change it. Everything it
// returns is untrusted page content. It never returns what is typed in a
// password, card or code field.
//
// Every usable item gets a number. A number belongs to one item of one page
// for as long as the page lives, and is never given to another item.
async (op, args) => {
  const eva = globalThis.evaScreen ||= { items: new Map(), numbers: new WeakMap(), next: 1, lines: [], end: 0, changes: 0 };
  eva.next = Math.max(eva.next, args.next || 1);
  if (!eva.observer) {
    eva.observer = new MutationObserver((list) => { eva.changes += list.length; eva.last = list.at(-1).target; });
    eva.observer.observe(document, { subtree: true, childList: true, characterData: true, attributes: true });
  }

  const SKIP = new Set(["SCRIPT", "STYLE", "NOSCRIPT", "TEMPLATE", "HEAD", "SVG", "CANVAS", "VIDEO", "AUDIO", "OBJECT"]);
  const ROLES = new Set(["button", "link", "checkbox", "radio", "switch", "tab", "option", "menuitem", "menuitemcheckbox",
    "menuitemradio", "combobox", "textbox", "searchbox", "slider", "spinbutton", "treeitem"]);
  const PRIVATE = /passwor|passcode|\bpin\b|\botp\b|\bcvc\b|\bcvv\b|card.?number|security.?code|verification.?code|one.?time|\biban\b|\bssn\b|secret|token/i;
  const clean = (text, max) => {
    // Direction marks and other hidden characters could disguise a name.
    const plain = String(text || "").replace(/[\p{Cc}\p{Cf}]/gu, " ").replace(/\s+/g, " ").trim();
    return plain.length > max ? plain.slice(0, max - 1).trimEnd() + "…" : plain;
  };
  const style = (node) => node.ownerDocument.defaultView.getComputedStyle(node);
  const parent = (node) => node.parentElement || node.getRootNode().host || node.ownerDocument.defaultView.frameElement;

  // ---- What an item is -------------------------------------------------
  const kind = (node) => {
    const tag = node.tagName, type = tag === "INPUT" ? node.type : "";
    const role = (node.getAttribute("role") || "").trim().split(/\s+/)[0].toLowerCase();
    if (type === "hidden") return "";
    if (type === "password") return "password field";
    if (type === "file") return "file upload";
    if (tag === "SELECT") return "select";
    if (tag === "TEXTAREA") return role === "combobox" ? role : "textbox";
    if (["checkbox", "radio"].includes(type)) return role === "switch" ? role : type;
    if (["submit", "button", "reset", "image"].includes(type)) return "button";
    if (type === "range") return "slider";
    if (["date", "time", "datetime-local", "month", "week", "color"].includes(type)) return type.replace("-local", "") + " field";
    if (tag === "INPUT") return role === "combobox" ? role : "textbox";
    if (ROLES.has(role)) return role === "searchbox" || role === "spinbutton" ? "textbox" : role;
    if (tag === "BUTTON" || tag === "SUMMARY") return "button";
    if (tag === "A" && node.hasAttribute("href") || tag === "AREA") return "link";
    if (node.isContentEditable && !node.parentElement?.isContentEditable) return "textbox";
    // A page can make anything clickable. The pointer is the only sign of it.
    if (!["LABEL", "HTML", "BODY"].includes(tag) && style(node).cursor === "pointer" &&
      (!node.parentElement || style(node.parentElement).cursor !== "pointer") && !node.closest("a[href],button,label,[role=button],[role=link],[role=option],[role=tab],[role=menuitem]") &&
      !node.querySelector("a[href],button,input,select,textarea,[role]") && clean(node.innerText, 100)) return "clickable";
    return "";
  };
  // Something that takes text, not a list that only looks like a field.
  const field = (node, role) => /textbox|combobox|field/.test(role) && (/^(INPUT|TEXTAREA)$/.test(node.tagName) || node.isContentEditable);
  const label = (node) => clean([...(node.labels || [])].map((l) => l.innerText).join(" "), 100);
  const name = (node, role, max = 100) => {
    const by = (node.getAttribute("aria-labelledby") || "").split(/\s+/).filter(Boolean)
      .map((id) => node.getRootNode().getElementById?.(id)?.innerText || "").join(" ");
    const own = role === "button" && node.tagName === "INPUT" ? node.value : field(node, role) || /^(INPUT|SELECT)$/.test(node.tagName) ? "" : node.innerText;
    const picture = () => [...node.querySelectorAll("img[alt],svg title,[aria-label]")].map((n) => n.alt || n.getAttribute("aria-label") || n.textContent).join(" ");
    for (const text of [by, node.getAttribute("aria-label"), label(node), own, picture(), node.getAttribute("placeholder"),
      node.getAttribute("title"), node.getAttribute("alt"), node.getAttribute("name")]) {
      const found = clean(text, max);
      if (found) return found;
    }
    return "";
  };
  const secret = (node, role) => role === "password field" ||
    /cc-|one-time-code|password/.test(node.getAttribute("autocomplete") || "") ||
    field(node, role) && PRIVATE.test([name(node, role), node.id, node.getAttribute("name")].join(" "));
  const options = (node) => [...node.options].filter((o) => !o.disabled || o.selected).map((o) => clean(o.label || o.text, 40));
  const state = (node, role) => {
    const out = [], is = (key) => node.getAttribute("aria-" + key);
    if (field(node, role)) {
      const value = node.isContentEditable ? node.innerText : node.value ?? "";
      if (!String(value).trim()) out.push("empty");
      else out.push(secret(node, role) ? "filled" : "value " + JSON.stringify(clean(value, 80)));
    }
    if (node.tagName === "SELECT") {
      out.push("chosen " + JSON.stringify(clean([...node.selectedOptions].map((o) => o.label || o.text).join(", "), 60)));
      const all = options(node);
      out.push("options: " + all.slice(0, 12).join(", ") + (all.length > 12 ? " and " + (all.length - 12) + " more" : ""));
    }
    if (role === "slider") out.push("value " + clean(node.value ?? is("valuenow"), 20));
    if (/checkbox|radio|switch/.test(role)) {
      const on = "checked" in node ? node.checked : is("checked") === "true";
      out.push(role === "switch" ? on ? "on" : "off" : on ? "checked" : "not checked");
    }
    if (is("selected") === "true") out.push("selected");
    if (is("pressed") === "true") out.push("pressed");
    if (is("expanded")) out.push(is("expanded") === "true" ? "open" : "closed");
    if (node.required || is("required") === "true") out.push("required");
    if (is("invalid") === "true") out.push("not valid");
    if (off(node)) out.push("disabled");
    return out;
  };
  const off = (node) => node.matches(":disabled") || Boolean(node.closest("[aria-disabled=true],[inert]"));

  // ---- Where it is -----------------------------------------------------
  // The place inside the top page, also for an item in a frame of the same site.
  const place = (node, rect = node.getBoundingClientRect()) => {
    let x = rect.x, y = rect.y;
    for (let frame = node.ownerDocument.defaultView.frameElement; frame; frame = frame.ownerDocument.defaultView.frameElement) {
      const outer = frame.getBoundingClientRect();
      x += outer.x + frame.clientLeft; y += outer.y + frame.clientTop;
    }
    return { x, y, w: rect.width, h: rect.height };
  };
  // Styled boxes often hide the real input. Their label takes the click.
  const body = (node) => {
    const box = node.getBoundingClientRect();
    if (/^(checkbox|radio|file)$/.test(node.type || "") && node.labels?.length && (box.width < 4 || style(node).opacity === "0")) return node.labels[0];
    return node;
  };
  const inside = (outer, node) => { for (; node; node = parent(node)) if (node === outer) return true; return false; };
  // The front item at a point of the top page.
  const front = (x, y) => {
    let root = document, node = null;
    for (;;) {
      const hit = root.elementFromPoint(x, y);
      if (!hit || hit === node) return node;
      node = hit;
      if (hit.shadowRoot) root = hit.shadowRoot;
      else if (hit.tagName === "IFRAME" && inner(hit)) {
        const box = hit.getBoundingClientRect(); x -= box.x + hit.clientLeft; y -= box.y + hit.clientTop; root = inner(hit);
      } else return hit;
    }
  };
  const inner = (frame) => { try { return frame.contentDocument; } catch { return null; } };
  // An item inside another one takes its own clicks. Only a field, or the same words, still mean the outer one.
  const owns = (node, hit) => {
    for (let up = hit; up !== node; up = parent(up)) {
      const role = kind(up);
      if (role && !field(up, role) && name(up, role) !== name(node, kind(node))) return false;
    }
    return true;
  };
  const takes = (node, hit) => Boolean(hit) && (inside(node, hit) && owns(node, hit) || [...(node.labels || [])].some((l) => inside(l, hit) && (!hit.closest("a,button") || hit === node)));
  // A point where a click reaches this item, or what is in front of it.
  const reach = (node) => {
    const target = body(node);
    let cover = null;
    for (const rect of [...target.getClientRects()].slice(0, 4)) {
      const box = place(target, rect);
      for (const [dx, dy] of [[.5, .5], [.2, .5], [.8, .5], [.5, .2], [.5, .8], [.1, .1], [.9, .9]]) {
        const x = box.x + box.w * dx, y = box.y + box.h * dy;
        if (x < 0 || y < 0 || x >= innerWidth || y >= innerHeight) continue;
        const hit = front(x, y);
        if (takes(node, hit)) return { x: Math.round(x), y: Math.round(y) };
        cover ||= hit;
      }
    }
    return { cover };
  };
  // A row of a table or list, or one of several equal blocks.
  const rows = new WeakMap();
  const isRow = (node) => {
    if (rows.has(node)) return rows.get(node);
    const group = node.parentElement?.children || [], short = () => (node.innerText || "").length < 300;
    const equal = () => node.children.length > 0 && node.className && [...group].filter((n) => n.tagName === node.tagName && n.className === node.className).length > 2;
    const found = (node.matches("tr,li,[role=row],[role=listitem],article") || equal()) && short();
    rows.set(node, found);
    return found;
  };
  // Text that tells equal buttons apart, such as the row of a table.
  const near = (node) => {
    let up = node.parentElement;
    for (let i = 0; up && i < 5 && !isRow(up); i++) up = up.parentElement;
    return up && isRow(up) ? clean(up.innerText.trim().replace(/\s*[\n\t]+\s*/g, " | "), 160) : "";
  };
  const address = (node, role) => {
    const link = role === "link" ? node.closest("a,area") : null;
    try { return link ? new URL(link.getAttribute("href"), node.baseURI).href : ""; } catch { return ""; }
  };
  const number = (node, role) => {
    let n = eva.numbers.get(node);
    if (!n) { n = eva.next++; eva.numbers.set(node, n); }
    eva.items.set(n, { node, role, name: name(node, role), near: near(node), href: address(node, role) });
    return n;
  };

  // ---- The page as short lines ------------------------------------------
  const modal = () => [...document.querySelectorAll("dialog:modal,[aria-modal=true]")].filter((n) => n.checkVisibility({ opacityProperty: true, visibilityProperty: true })).pop();
  const outline = () => {
    const lines = [], root = modal() || document.body;
    let line = null, count = 0;
    const put = (text, node, item) => {
      line ||= { text: "", top: Infinity, bottom: -Infinity, items: 0 };
      const box = place(node.nodeType === 3 ? node.parentElement : node);
      line.top = Math.min(line.top, box.y); line.bottom = Math.max(line.bottom, box.y + box.h);
      line.text += (line.text && !/[\s(]$/.test(line.text) ? " " : "") + text;
      if (item) line.items++;
    };
    const brk = (joined) => {
      if (!line?.text.trim()) return;
      if (joined) { if (!/\|\s*$/.test(line.text)) line.text += " |"; return; }
      line.text = line.text.replace(/\s*\|\s*$/, "").trim();
      if (line.text) lines.push(line);
      line = null;
    };
    const walk = (node, inRow, quiet) => {
      if (++count > 12000 || lines.length > 1500) return;
      if (node.nodeType === 3) {
        const text = quiet ? "" : clean(node.textContent, op === "read" ? 8000 : 600);
        if (text) put(text, node);
        return;
      }
      if (node.nodeType !== 1 || SKIP.has(node.tagName.toUpperCase()) || node.getAttribute("aria-hidden") === "true") return;
      const css = style(node);
      if (css.display === "none") return;
      const role = kind(node), box = node.getBoundingClientRect();
      const seen = css.visibility === "visible" && (css.opacity !== "0" || role && body(node) !== node);
      if (css.opacity === "0" && !seen) return;
      if (role && seen && (box.width > 0 && box.height > 0 || body(node) !== node)) {
        const words = ["[" + number(node, role) + "]", role, JSON.stringify(name(node, role)), ...state(node, role)];
        if (box.y < innerHeight && box.bottom > 0 && reach(node).cover) words.push("covered");
        put(words.join(" "), node, true);
        if (node.shadowRoot || node.children.length && !field(node, role) && node.tagName !== "SELECT") for (const child of (node.shadowRoot || node).children) walk(child, true, true);
        return;
      }
      if (node.tagName === "IFRAME") {
        const doc = inner(node);
        if (box.width < 20 || box.height < 20) return;
        if (doc?.body) { brk(false); walk(doc.body, false, quiet); brk(false); return; }
        if (checkOf(node)) { put("(a check for robots by " + checkOf(node) + ", only the person may answer it)", node); return; }
        let host = ""; try { host = new URL(node.src).host; } catch { /* no address */ }
        const at = place(node);
        put("(embedded page" + (host ? " from " + host : "") + " at x " + Math.round(at.x + at.w / 2) + ", y " + Math.round(at.y + at.h / 2) + ", not readable)", node);
        return;
      }
      if (node.tagName === "BR") { brk(inRow); return; }
      if (node.tagName === "IMG") { if (!quiet && clean(node.alt, 80)) put("(picture: " + clean(node.alt, 80) + ")", node); return; }
      if (node.tagName === "LABEL" && node.control && kind(node.control)) quiet = true;
      const inline = /^(inline|contents|ruby)/.test(css.display);
      const starts = !inRow && isRow(node);
      if (node.tagName === "DETAILS" && !node.open) { const head = node.querySelector("summary"); if (head) walk(head, inRow, quiet); return; }
      if (!inline) brk(inRow);
      if (/^H[1-4]$/.test(node.tagName) && !quiet) put("#", node);
      for (const child of node.shadowRoot ? node.shadowRoot.childNodes : node.tagName === "SLOT" && node.assignedNodes().length ? node.assignedNodes() : node.childNodes)
        walk(child, inRow || starts, quiet);
      if (!inline) brk(inRow);
    };
    if (root) walk(root, false, false);
    brk(false);
    return { lines, front: root && root !== document.body };
  };
  const cut = (lines, from, budget) => {
    let size = 0, to = from;
    while (to < lines.length && (to === from || size + lines[to].text.length < budget)) size += lines[to++].text.length + 1;
    return to;
  };
  const items = (lines) => lines.reduce((sum, line) => sum + line.items, 0);
  const show = (page, from, budget) => {
    const to = cut(page.lines, from, budget);
    eva.lines = page.lines.map((line) => line.text); eva.end = to; eva.front = page.front;
    return { text: page.lines.slice(from, to).map((line) => line.text.slice(0, 700)).join("\n"), above: from, below: page.lines.length - to,
      items_below: items(page.lines.slice(to)), front: page.front };
  };
  const active = () => {
    let node = document.activeElement;
    for (let next; next = node?.shadowRoot?.activeElement || node?.tagName === "IFRAME" && inner(node)?.activeElement; ) node = next;
    return node === document.body ? null : node;
  };
  const seen = (node) => node.checkVisibility({ opacityProperty: true, visibilityProperty: true }) && node.getClientRects().length > 0;

  // ---- Checks that want to know whether a person is here ----------------
  // Eva never answers one. It only has to see that one is there.
  const CHECKS = {
    reCAPTCHA: "iframe[src*='/recaptcha/']:not([src*='size=invisible']),.g-recaptcha:not([data-size=invisible])",
    hCaptcha: "iframe[src*='hcaptcha.com'],.h-captcha:not([data-size=invisible])",
    Cloudflare: "iframe[src*='challenges.cloudflare.com'],.cf-turnstile,#challenge-stage,#challenge-form",
    DataDome: "iframe[src*='captcha-delivery.com']",
    HUMAN: "#px-captcha",
    "Arkose Labs": "iframe[src*='arkoselabs.com'],iframe[src*='funcaptcha.com']",
    AWS: "iframe[src*='captcha.awswaf.com'],awswaf-captcha",
  };
  const ASKS_PERSON = /checking (if the site connection is secure|your browser)|just a moment|(verify|confirm|make sure|prove)( that)? you('|’)?( a)?re( not)? (a )?(human|robot|bot)|are you (a )?(human|robot)|i('|’)m not a robot|unusual traffic|automated (queries|requests)|bots use|kein (robot|bot)|ungewöhnlichen datenverkehr|dass sie ein mensch sind|insan olduğunuzu|robot olmadığınızı|olağan dışı trafik/i;
  const checkOf = (node) => Object.keys(CHECKS).find((name) => node.closest?.(CHECKS[name])) || "";
  const checks = () => [...document.querySelectorAll(Object.values(CHECKS).join())].filter((node) => {
    const box = node.getBoundingClientRect();
    return !node.closest(".grecaptcha-badge") && box.width > 20 && box.height > 20 && box.bottom > 0 && box.right > 0 && seen(node);
  });
  // The name of a check that stands in the way of this page, or nothing. A check
  // beside a form that can still be read is only named where it stands.
  const robot = () => {
    if (/^\/sorry\//.test(location.pathname) && /(^|\.)google\./.test(location.hostname)) return "Google";
    if (document.querySelector("script[src*='/challenge-platform/'][src*='orchestrate']")) return "Cloudflare";
    if (document.querySelector("[class^=anomaly-modal]")) return "a picture puzzle";
    const boxes = checks();
    // The pictures to choose from cover the page.
    const open = boxes.find((node) => /bframe|frame=challenge/.test(node.src || ""));
    if (open) return checkOf(open);
    const small = document.body && document.body.getElementsByTagName("*").length < 400 ? document.body.innerText : "";
    if (!small || small.length > 1500 || [...document.querySelectorAll("input,textarea")].some((node) => field(node, kind(node)) && seen(node))) return "";
    if (boxes.length) return checkOf(boxes[0]);
    return ASKS_PERSON.test(document.title + "\n" + small) ? "a check of the site" : "";
  };
  // Whether the page wants a sign-in: a form for it, a link to it, or neither.
  const SIGN_IN = /^(sign|log) ?in\b|^login\b|^(anmelden|einloggen|se connecter|connexion|iniciar sesi[oó]n|acceder|entrar|accedi|inloggen|logga in|log ind|logg inn|giriş yap|oturum aç|zaloguj)/i;
  const login = () => {
    const form = [...document.querySelectorAll("input[type=password],input[autocomplete~=username],input[autocomplete~=webauthn]")].some(seen);
    if (form || /(^|[/_-])(log-?in|sign-?in|sso)([/_.-]|$)/i.test(location.pathname)) return "form";
    const link = (node) => SIGN_IN.test(clean(node.innerText || node.value || node.getAttribute("aria-label"), 60)) && seen(node);
    return [...document.querySelectorAll("a,button,[role=button],input[type=submit]")].some(link) ? "link" : "";
  };
  const describe = (node) => {
    const holder = node?.closest?.("dialog,[role=dialog],[aria-modal=true]") || node;
    return clean(holder?.getAttribute?.("aria-label") || holder?.innerText, 80);
  };

  const find = (n) => {
    const item = eva.items.get(n), node = item?.node;
    if (!node?.isConnected) return { problem: "gone" };
    const role = kind(node);
    if (role !== item.role || name(node, role) !== item.name || near(node) !== item.near || address(node, role) !== item.href) return { problem: "different" };
    return { node, role };
  };
  // A page of another site, or a part that its own site keeps closed. What is typed goes on inside.
  const closed = (node) => node.tagName === "IFRAME" ? !inner(node) : node.tagName.includes("-") && !node.shadowRoot && !node.hasAttribute("tabindex");
  const facts = (node, role) => {
    const box = place(body(node)), form = node.closest("form") || node.hasAttribute("form"), link = role === "link" ? node.closest("a,area") : null;
    const left = Math.max(0, box.x), top = Math.max(0, box.y);
    return { role, name: name(node, role), words: name(node, role, 2000), near: near(node), href: clean(address(node, role), 4000), download: Boolean(link?.hasAttribute("download")),
      submits: Boolean(form) && (role === "button" || /^(submit|image)$/.test(node.type || "")),
      secret: secret(node, role), unseen: closed(node), framed: node.ownerDocument !== document, path: location.pathname.slice(0, 300),
      asks: clean(node.closest("dialog,[role=dialog],[role=alertdialog],[aria-modal=true]")?.innerText, 400),
      box: { x: Math.round(left), y: Math.round(top), w: Math.round(Math.min(innerWidth, box.x + box.w) - left), h: Math.round(Math.min(innerHeight, box.y + box.h) - top) } };
  };
  const still = async (node) => {
    let last = "";
    for (let i = 0; i < 12; i++) {
      const box = place(node), now = Math.round(box.x) + "," + Math.round(box.y);
      if (now === last) return true;
      last = now;
      await new Promise((done) => setTimeout(done, 50));
    }
    return false;
  };

  // Short text such as "Searching…" that the page has just put there.
  const waiting = () => {
    const node = eva.last?.nodeType === 3 ? eva.last.parentElement : eva.last;
    if (!node?.isConnected || node === document.body || node.closest("a,button")) return "";
    const text = clean(node.innerText, 200);
    return text.length < 60 && /\p{L}{3}.*(…|\.\.\.)$/u.test(text) && node.checkVisibility() ? text : "";
  };

  const act = {
    look: () => {
      const page = outline(), at = page.lines.findIndex((line) => line.bottom > 0);
      return show(page, Math.max(0, at), args.budget);
    },
    more: () => { const page = outline(); return show(page, Math.min(eva.end, Math.max(0, page.lines.length - 1)), args.budget); },
    // Only what is new since the last look, or the whole view when most of it is.
    changed: () => {
      const page = outline(), before = new Set(eva.lines), now = page.lines.map((line) => line.text), after = new Set(now);
      const fresh = now.filter((text) => !before.has(text)), gone = eva.lines.filter((text) => !after.has(text));
      if (!eva.lines.length || page.front !== eva.front || fresh.length > 40 || fresh.length > 8 && fresh.length * 2 > now.length) return { ...act.look(), whole: true };
      const text = fresh.join("\n");
      if (text.length > args.budget) return { ...act.look(), whole: true };
      eva.lines = now;
      return { text, gone: gone.slice(0, 5).map((text) => clean(text, 160)), whole: false };
    },
    pulse: () => ({ changes: eva.changes, busy: Boolean([...document.querySelectorAll("[aria-busy=true],[role=progressbar]")].find((n) => n.checkVisibility())),
      waiting: waiting(),
      found: args.text ? document.body?.innerText.toLowerCase().includes(args.text.toLowerCase()) : false }),
    aim: async () => {
      let node, role, point = null;
      if (args.element) {
        const found = find(args.element);
        if (found.problem) return found;
        ({ node, role } = found);
        if (off(node)) return { problem: "disabled" };
        const at = reach(node);
        if (at.x === undefined) body(node).scrollIntoView({ block: "center", inline: "center", behavior: "instant" });
        if (!await still(body(node))) return { problem: "moving" };
        point = reach(node);
        if (point.x === undefined) return { problem: !point.cover ? "hidden" : inside(node, point.cover) ? "inner" : "covered", by: describe(point.cover) };
      } else {
        node = args.focused ? active() : front(args.x, args.y); point = args.focused ? {} : { x: args.x, y: args.y };
        for (let up = node; up && !role; up = parent(up)) if (kind(up)) { node = up; role = kind(up); }
        if (!node) return { problem: "hidden" };
        role ||= "";
      }
      return { ...facts(node, role), ...point, element: number(node, role), robot: robot(), check: checkOf(node) };
    },
    // The last look before the click: the same item must still be in front.
    check: () => {
      const found = find(args.element);
      if (found.problem) return found;
      return takes(found.node, front(args.x, args.y)) ? {} : { problem: "moved" };
    },
    focus: () => {
      const found = find(args.element);
      if (found.problem) return found;
      const { node, role } = found;
      node.focus();
      const root = node.getRootNode();
      if (root.activeElement !== node && !node.contains(root.activeElement)) return { problem: "hidden" };
      if (args.text === undefined) return {};
      if (node.readOnly) return { problem: "disabled" };
      if (node.tagName === "INPUT" && (/ field$/.test(role) && role !== "password field" || role === "slider")) {
        const before = node.value, want = args.text.trim();
        node.value = want;
        // The browser drops what the field does not take. The old value stays then.
        const wrong = role === "slider" ? !want || isNaN(want) : role === "color field" ? node.value !== want.toLowerCase() : want && !node.value;
        if (wrong) { node.value = before; return { problem: "format" }; }
        node.dispatchEvent(new Event("input", { bubbles: true })); node.dispatchEvent(new Event("change", { bubbles: true }));
        return { done: true };
      }
      if (!field(node, role)) return { problem: "not a field" };
      if (node.select) node.select(); else node.ownerDocument.getSelection().selectAllChildren(node);
      return {};
    },
    pick: () => {
      const found = find(args.element);
      if (found.problem) return found;
      if (found.node.tagName !== "SELECT") return { problem: "not a list" };
      const all = [...found.node.options].filter((o) => !o.disabled), want = clean(args.text, 200).toLowerCase();
      const text = (o) => clean(o.label || o.text, 200).toLowerCase();
      const part = all.filter((o) => text(o).includes(want));
      const option = all.find((o) => text(o) === want) || all.find((o) => o.value.toLowerCase() === want) || (part.length === 1 ? part[0] : null);
      if (!option) return { problem: "no option", by: options(found.node).slice(0, 40).join(", ") };
      if (found.node.multiple) option.selected = true; else found.node.value = option.value, option.selected = true;
      found.node.dispatchEvent(new Event("input", { bubbles: true })); found.node.dispatchEvent(new Event("change", { bubbles: true }));
      return {};
    },
    read: () => {
      const page = outline(), links = [], seen = new Set();
      // "asks": people sign in on this page. "offers": it only has a Sign in button.
      const shown = (node) => node.checkVisibility({ opacityProperty: true, visibilityProperty: true });
      const asks = [...document.querySelectorAll('input[type="password"]')].some(shown) || /(^|[/_-])(sign-?in|log-?in)(\/|$)/i.test(location.pathname);
      const offers = () => [...document.querySelectorAll("a, button")].some((node) => /^(sign|log) ?in( to .{1,30})?$/i.test(clean(node.innerText, 60)) && shown(node));
      for (const node of document.querySelectorAll("a[href]")) {
        if (links.length >= 80) break;
        const text = clean(node.innerText || node.getAttribute("aria-label"), 100), url = String(node.href || "");
        if (!text || !/^https?:/.test(url) || url.length > 300 || seen.has(url) || !node.checkVisibility({ opacityProperty: true, visibilityProperty: true })) continue;
        seen.add(url); links.push({ text, url });
      }
      const text = page.lines.map((line) => line.text.replace(/\[\d+\] (link|clickable|button) ("(?:[^"\\]|\\.)*")/g, (_, role, name) => JSON.parse(name))).join("\n").slice(0, 24000);
      return { text, links, login: login() };
    },
  };
  const answer = await act[op]();
  if (/^(look|more|changed|pulse|read)$/.test(op)) answer.robot = robot();
  if (op === "pulse") answer.check = checkOf(checks()[0] || document);
  return { ...answer, next: eva.next };
}
