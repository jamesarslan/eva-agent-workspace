// Draws the LaTeX that models write in their answers with MathML, which the browser lays out itself.
// Builds elements only. A formula with anything unknown in it is not drawn at all.

const LONGEST = 4000;
const DEEPEST = 40;
const UNKNOWN = new Error("not a formula Eva can draw");

// What stands directly behind a word such as "sin". Everything else keeps a small distance.
const CLOSE_TO_NAME = /(?=[([{|)\]},.^_&]|\\(?:[^A-Za-z]|left|right|big|Big|end|cr)|$)/y;

const words = (text) => text.trim().split(/\s+/);
const pairs = (text) => Object.fromEntries(words(text).map((pair) => pair.split("=")));

const LETTERS = pairs(`alpha=α beta=β gamma=γ delta=δ epsilon=ϵ varepsilon=ε zeta=ζ eta=η theta=θ vartheta=ϑ
  iota=ι kappa=κ lambda=λ mu=μ nu=ν xi=ξ pi=π varpi=ϖ rho=ρ varrho=ϱ sigma=σ varsigma=ς tau=τ upsilon=υ
  phi=ϕ varphi=φ chi=χ psi=ψ omega=ω ell=ℓ imath=ı jmath=ȷ`);
const UPRIGHT = pairs(`Gamma=Γ Delta=Δ Theta=Θ Lambda=Λ Xi=Ξ Pi=Π Sigma=Σ Upsilon=Υ Phi=Φ Psi=Ψ Omega=Ω
  infty=∞ partial=∂ nabla=∇ hbar=ℏ Re=ℜ Im=ℑ aleph=ℵ emptyset=∅ varnothing=∅ angle=∠ triangle=△ degree=°
  top=⊤ bot=⊥ square=□ blacksquare=■ checkmark=✓ ldots=… dots=… cdots=⋯ dotsb=⋯ dotsc=… vdots=⋮ ddots=⋱`);
const SIGNS = pairs(`times=× div=÷ cdot=⋅ pm=± mp=∓ ast=∗ star=⋆ circ=∘ bullet=• oplus=⊕ ominus=⊖ otimes=⊗ odot=⊙
  cup=∪ cap=∩ setminus=∖ wedge=∧ land=∧ vee=∨ lor=∨ neg=¬ lnot=¬ forall=∀ exists=∃ nexists=∄
  le=≤ leq=≤ leqslant=⩽ ge=≥ geq=≥ geqslant=⩾ ne=≠ neq=≠ ll=≪ gg=≫ equiv=≡ approx=≈ sim=∼ simeq=≃ cong=≅
  propto=∝ in=∈ notin=∉ ni=∋ subset=⊂ supset=⊃ subseteq=⊆ supseteq=⊇ subsetneq=⊊ mid=∣ nmid=∤ parallel=∥ perp=⊥
  to=→ rightarrow=→ leftarrow=← gets=← leftrightarrow=↔ uparrow=↑ downarrow=↓ mapsto=↦ longrightarrow=⟶
  longleftarrow=⟵ hookrightarrow=↪ rightleftharpoons=⇌ Rightarrow=⇒ Leftarrow=⇐ Leftrightarrow=⇔ implies=⟹
  impliedby=⟸ iff=⟺ Longrightarrow=⟹ Longleftrightarrow=⟺ therefore=∴ because=∵ colon=: models=⊨ vdash=⊢
  lt=< gt=> prec=≺ succ=≻ asymp=≍ doteq=≐ triangleq=≜ coloneqq=≔`);
const LARGE = pairs("sum=∑ prod=∏ coprod=∐ bigcup=⋃ bigcap=⋂ bigoplus=⨁ bigotimes=⨂ bigvee=⋁ bigwedge=⋀");
const INTEGRALS = pairs("int=∫ iint=∬ iiint=∭ oint=∮");
const BRACKETS = pairs(`lbrace={ rbrace=} lbrack=[ rbrack=] langle=⟨ rangle=⟩ lfloor=⌊ rfloor=⌋ lceil=⌈ rceil=⌉
  vert=| lvert=| rvert=| Vert=‖ lVert=‖ rVert=‖ backslash=∖`);
const FUNCTIONS = new Set(words(`sin cos tan cot sec csc arcsin arccos arctan sinh cosh tanh coth log ln lg exp
  deg dim ker hom arg`));
const LIMITS = new Set(words("lim max min sup inf det gcd Pr limsup liminf argmax argmin lcm"));
const SPACES = { ",": "0.167em", ":": "0.222em", ">": "0.222em", ";": "0.278em", "!": "-0.167em", " ": "0.25em",
  quad: "1em", qquad: "2em", enspace: "0.5em", thinspace: "0.167em" };
const OVER = pairs("hat=^ widehat=^ bar=¯ overline=‾ vec=→ overrightarrow=→ dot=˙ ddot=¨ tilde=~ widetilde=~ check=ˇ");
const WIDE = new Set(words("widehat overline overrightarrow widetilde"));
const BIG = { big: "1.2em", Big: "1.8em", bigg: "2.4em", Bigg: "3em" };
const FENCES = { matrix: ["", ""], smallmatrix: ["", ""], pmatrix: ["(", ")"], bmatrix: ["[", "]"], Bmatrix: ["{", "}"],
  vmatrix: ["|", "|"], Vmatrix: ["‖", "‖"], cases: ["{", ""], array: ["", ""] };
const ALIGNED = new Set(words("align aligned alignat split eqnarray gather gathered equation multline"));

// The first capital, small letter and digit of an alphabet, and the letters that Unicode had before.
const ALPHABETS = {
  mathbf: [0x1d400, 0x1d41a, 0x1d7ce, {}],
  boldsymbol: [0x1d468, 0x1d482, 0x1d7ce, {}],
  mathbb: [0x1d538, 0x1d552, 0x1d7d8, pairs("C=ℂ H=ℍ N=ℕ P=ℙ Q=ℚ R=ℝ Z=ℤ")],
  mathcal: [0x1d49c, 0x1d4b6, 0, pairs("B=ℬ E=ℰ F=ℱ H=ℋ I=ℐ L=ℒ M=ℳ R=ℛ e=ℯ g=ℊ o=ℴ")],
};
ALPHABETS.bm = ALPHABETS.boldsymbol;
ALPHABETS.mathscr = ALPHABETS.mathcal;

function make(tag, content = [], attributes = {}) {
  const node = document.createElementNS(document.querySelector("math").namespaceURI, tag);
  for (const [name, value] of Object.entries(attributes)) node.setAttribute(name, value);
  node.append(...[content].flat());
  return node;
}

const group = (nodes) => (nodes.length === 1 ? nodes[0] : make("mrow", nodes));
const sign = (char, attributes) => make("mo", char, attributes);
const space = (width) => make("mspace", [], { width });
const fence = (char) => (char ? [sign(char, { fence: "true", stretchy: "true", symmetric: "true" })] : []);
const upright = (text) => make("mi", text, text.length === 1 ? { mathvariant: "normal" } : {});

function styled(char, [capital, small, digit, own]) {
  if (own[char]) return own[char];
  const first = /[A-Z]/.test(char) ? [capital, "A"] : /[a-z]/.test(char) ? [small, "a"] : /\d/.test(char) && digit ? [digit, "0"] : null;
  if (!first) throw UNKNOWN;
  return String.fromCodePoint(first[0] + char.charCodeAt(0) - first[1].charCodeAt(0));
}

class Reader {
  constructor(src) {
    this.src = src;
    this.at = 0;
    this.depth = 0;
  }

  /** What `pattern` finds here, and moves past it. */
  take(pattern) {
    pattern.lastIndex = this.at;
    const found = pattern.exec(this.src);
    if (found) this.at = pattern.lastIndex;
    return found;
  }

  blank() {
    this.take(/\s*/y);
  }

  /** Everything up to `end`, which must come. Without `end` everything there is. */
  row(end) {
    this.depth += 1;
    if (this.depth > DEEPEST) throw UNKNOWN;
    const nodes = [];
    let before = null;
    for (;;) {
      this.blank();
      if (end ? this.take(end) : this.at >= this.src.length) break;
      if (this.at >= this.src.length) throw UNKNOWN;
      const atom = this.scripts(this.atom());
      // A sign without anything before it belongs to what follows, as in "= -3".
      if (/^[−+±∓]$/.test(atom.node.textContent) && atom.node.localName === "mo" && (!before || before.opens)) {
        atom.node.setAttribute("form", "prefix");
      }
      if (atom.named && before && !before.opens) nodes.push(space("0.167em"));
      nodes.push(atom.node);
      this.blank();
      if (atom.named && !this.take(CLOSE_TO_NAME)) nodes.push(space("0.167em"));
      before = atom;
    }
    this.depth -= 1;
    return nodes;
  }

  /** What a command works on: a group, or the one sign that follows. */
  argument() {
    this.blank();
    if (this.take(/\{/y)) return group(this.row(/\}/y));
    const digit = this.take(/\d/y);
    return digit ? make("mn", digit[0]) : this.atom().node;
  }

  /** The words of a group, exactly as they stand. */
  words() {
    const found = this.take(/\s*\{((?:[^{}$\\]|\\[%$_&# ])*)\}/y);
    if (!found) throw UNKNOWN;
    return found[1].replace(/\\(.)/g, "$1").replace(/\s+/g, " ").replace(/^ | $/g, "\u00a0");
  }

  /** `limits`: scripts stand above and below. `named`: a word such as "sin". `opens`: a value follows. */
  atom() {
    this.blank();
    const number = this.take(/\d+(?:,\d{3}(?!\d))*(?:\.\d+)?|\.\d+/y);
    if (number) return { node: make("mn", number[0]) };
    const command = this.take(/\\([A-Za-z]+|[^A-Za-z])/y);
    if (command) return this.command(command[1]);
    const [char] = this.take(/[^]/uy) || [];
    if (char === "{") return { node: group(this.row(/\}/y)) };
    if (char === "~") return { node: space(SPACES[" "]) };
    if (!char || /[}&$#^_\\]/.test(char)) throw UNKNOWN;
    if (/\p{L}/u.test(char)) return { node: make("mi", char) };
    if (char === "%" || char === "°" || char === "∞") return { node: upright(char) };
    if (/[([]/.test(char)) return { node: sign(char, { stretchy: "false" }), opens: true };
    if (/[)\]]/.test(char)) return { node: sign(char, { stretchy: "false" }) };
    if (char === "|") return { node: sign("|", { stretchy: "false", lspace: "0", rspace: "0" }) };
    const shown = { "-": "−", "*": "∗", "'": "′" }[char] || char;
    if (!/[+=<>/,;:!.?∗′…·×÷\p{Sm}]/u.test(shown)) throw UNKNOWN;
    return { node: sign(shown), opens: !/[!.?′…]/.test(shown) };
  }

  command(name) {
    const is = (table) => Object.hasOwn(table, name);
    if (is(LETTERS)) return { node: make("mi", LETTERS[name]) };
    if (is(UPRIGHT)) return { node: upright(UPRIGHT[name]) };
    if (is(SIGNS)) return { node: sign(SIGNS[name]), opens: true };
    if (is(LARGE)) return { node: sign(LARGE[name], { movablelimits: "true" }), limits: true, opens: true };
    if (is(INTEGRALS)) return { node: sign(INTEGRALS[name]), opens: true };
    if (is(BRACKETS)) return { node: sign(BRACKETS[name], { stretchy: "false" }), opens: /^l(?!vert)/i.test(name) };
    if (is(SPACES)) return { node: space(SPACES[name]) };
    if (is(OVER)) {
      const over = sign(OVER[name], { stretchy: String(WIDE.has(name)) });
      return { node: make("mover", [this.argument(), over], { accent: "true" }) };
    }
    if (is(ALPHABETS)) {
      const text = this.take(/\s*(?:\{\s*([A-Za-z0-9]+)\s*\}|([A-Za-z0-9]))/y);
      if (!text) throw UNKNOWN;
      return { node: upright([...(text[1] || text[2])].map((char) => styled(char, ALPHABETS[name])).join("")) };
    }
    if (is(BIG)) return this.sized(BIG[name]);
    if (/^(big|Big|bigg|Bigg)[lrm]$/.test(name)) return this.sized(BIG[name.slice(0, -1)]);
    if (FUNCTIONS.has(name)) return { node: upright(name), named: true };
    if (LIMITS.has(name)) return { node: sign(name.replace(/^(lim|arg)(?=.)/, "$1\u2009"), { movablelimits: "true", lspace: "0", rspace: "0" }), limits: true, named: true };
    if (/^[%$_&#]$/.test(name)) return { node: upright(name) };
    if (name === "{" || name === "}") return { node: sign(name, { stretchy: "false" }), opens: name === "{" };
    if (name === "|") return { node: sign("‖", { stretchy: "false", lspace: "0", rspace: "0" }) };
    return this.built(name);
  }

  /** The commands that put something together. */
  built(name) {
    switch (name) {
      case "frac": return { node: make("mfrac", [this.argument(), this.argument()]) };
      case "dfrac": case "cfrac": return { node: make("mstyle", make("mfrac", [this.argument(), this.argument()]), { displaystyle: "true" }) };
      case "tfrac": return { node: make("mstyle", make("mfrac", [this.argument(), this.argument()]), { displaystyle: "false" }) };
      case "binom": {
        const parts = make("mfrac", [this.argument(), this.argument()], { linethickness: "0" });
        return { node: make("mrow", [...fence("("), parts, ...fence(")")]) };
      }
      case "sqrt": {
        const root = this.take(/\s*\[/y) && group(this.row(/\]/y));
        return { node: root ? make("mroot", [this.argument(), root]) : make("msqrt", this.argument()) };
      }
      case "boxed": case "fbox": return { node: make("mrow", this.argument(), { class: "md-math-box" }) };
      case "cancel": return { node: make("mrow", this.argument(), { class: "md-math-cancel" }) };
      case "text": case "textrm": case "mbox": case "textit": return { node: make("mtext", this.words()) };
      case "textbf": return { node: make("mtext", this.words(), { class: "md-math-strong" }) };
      case "mathrm": return { node: upright(this.words().trim()) };
      case "operatorname": return { node: upright(this.words().trim()), named: true };
      case "underline": return { node: make("munder", [this.argument(), sign("_", { stretchy: "true" })]) };
      case "overbrace": return { node: make("mover", [this.argument(), sign("⏞", { stretchy: "true" })]), limits: true };
      case "underbrace": return { node: make("munder", [this.argument(), sign("⏟", { stretchy: "true" })]), limits: true };
      case "overset": case "stackrel": {
        const over = this.argument();
        return { node: make("mover", [this.argument(), over]), opens: true };
      }
      case "underset": {
        const under = this.argument();
        return { node: make("munder", [this.argument(), under]), opens: true };
      }
      case "xrightarrow": return { node: make("mover", [sign("→", { stretchy: "true" }), make("mpadded", this.argument(), { lspace: "0.4em", width: "+0.8em" })]), opens: true };
      case "bmod": return { node: sign("mod", { lspace: "0.222em", rspace: "0.222em" }), opens: true };
      case "pmod": return { node: make("mrow", [space("0.5em"), sign("(", { stretchy: "false" }), upright("mod"), space("0.333em"), this.argument(), sign(")", { stretchy: "false" })]) };
      case "not": {
        const next = this.atom();
        if (next.node.localName !== "mo") throw UNKNOWN;
        next.node.append("\u0338");
        return next;
      }
      case "tag": return { node: make("mrow", [space("2em"), make("mtext", "(" + this.words() + ")")]) };
      // How large to draw is the browser's part.
      case "displaystyle": case "textstyle": case "nonumber": case "notag": return { node: make("mrow") };
      case "left": return this.fenced();
      case "begin": return this.table();
      default: throw UNKNOWN;
    }
  }

  bracket() {
    const found = this.take(/\s*(?:\\([A-Za-z]+|[{}|])|([()[\]|/.<>]))/y);
    if (!found) throw UNKNOWN;
    const [, name, char] = found;
    if (char) return { ".": "", "<": "⟨", ">": "⟩" }[char] ?? char;
    if (name === "|") return "‖";
    if (name === "{" || name === "}") return name;
    if (!Object.hasOwn(BRACKETS, name)) throw UNKNOWN;
    return BRACKETS[name];
  }

  sized(size) {
    const char = this.bracket();
    return { node: sign(char, { stretchy: "true", symmetric: "true", minsize: size, maxsize: size, lspace: "0", rspace: "0" }), opens: /[([{⟨⌊⌈]/.test(char) };
  }

  fenced() {
    const nodes = fence(this.bracket());
    for (;;) {
      nodes.push(group(this.row(/\\(?=(?:right|middle)(?![A-Za-z]))/y)));
      const last = this.take(/right|middle/y)[0] === "right";
      nodes.push(...fence(this.bracket()));
      if (last) return { node: make("mrow", nodes) };
    }
  }

  table() {
    const kind = this.take(/\{([A-Za-z]+)\*?\}/y)?.[1];
    if (!kind || !(ALIGNED.has(kind) || Object.hasOwn(FENCES, kind))) throw UNKNOWN;
    const columns = kind === "array" ? this.take(/\s*\{([lcr\s]+)\}/y)?.[1].replace(/\s/g, "") : "";
    if (columns === undefined || (kind === "alignat" && !this.take(/\s*\{\d+\}/y))) throw UNKNOWN;
    const side = (index) => {
      if (kind === "array") return { l: "left", r: "right" }[columns[index]];
      if (kind === "cases") return "left";
      return ALIGNED.has(kind) && !/^gather/.test(kind) ? (index % 2 ? "left" : "right") : undefined;
    };
    const rows = [[]];
    for (let more = true; more; ) {
      const cells = rows.at(-1);
      const cell = this.row(/(?=&|\\\\|\\cr(?![A-Za-z])|\\end(?![A-Za-z]))/y);
      const align = side(cells.length);
      cells.push(make("mtd", cell, align ? { class: "md-math-" + align } : {}));
      const next = this.take(/&|(?:\\\\|\\cr)(?:\s*\[[^\]]*\])?|\\end\{([A-Za-z]+)\*?\}/y);
      if (!next) throw UNKNOWN;
      if (next[1] && next[1] !== kind) throw UNKNOWN;
      if (next[1]) more = false;
      else if (next[0] !== "&") rows.push([]);
    }
    // A line break at the very end starts no line.
    if (rows.length > 1 && rows.at(-1).length === 1 && !rows.at(-1)[0].childNodes.length) rows.pop();
    const drawn = make("mtable", rows.map((cells) => make("mtr", cells)), ALIGNED.has(kind) ? { class: "md-math-lines", displaystyle: "true" } : {});
    const [open, close] = FENCES[kind] || ["", ""];
    return { node: open || close ? make("mrow", [...fence(open), drawn, ...fence(close)]) : drawn };
  }

  scripts(atom) {
    let { node, limits = false } = atom;
    let [below, above] = [null, null];
    for (;;) {
      this.blank();
      const mark = this.take(/[_^]|'+|\\(?:no)?limits(?![A-Za-z])/y)?.[0];
      if (!mark) break;
      if (mark.startsWith("\\")) limits = mark === "\\limits";
      else if (mark === "_" && !below) below = this.argument();
      else if (mark === "^" && !above) above = this.argument();
      else if (mark[0] === "'" && !above) {
        const primes = sign("′".repeat(mark.length));
        above = this.take(/\^/y) ? make("mrow", [primes, this.argument()]) : primes;
      } else throw UNKNOWN;
    }
    if (!below && !above) return atom;
    const [both, under, over] = limits ? ["munderover", "munder", "mover"] : ["msubsup", "msub", "msup"];
    if (below && above) node = make(both, [node, below, above]);
    else node = below ? make(under, [node, below]) : make(over, [node, above]);
    return { ...atom, node };
  }
}

function draw(tex, display) {
  if (tex.length > LONGEST) return null;
  try {
    const nodes = new Reader(tex).row();
    if (!nodes.length) return null;
    const math = make("math", nodes, display ? { display: "block" } : {});
    const box = document.createElement("span");
    box.className = display ? "md-formula" : tex.length > 60 ? "md-math is-long" : "md-math";
    box.append(math);
    return box;
  } catch (error) {
    if (error !== UNKNOWN) throw error;
    return null;
  }
}

/** Whether the text between two dollar signs surely is a formula: not a price, a variable or a sentence. */
function surely(tex) {
  if (/^[-+]?\d+(?:[.,]\d+)*%?$|^[A-Za-z]{1,3}'*$/.test(tex)) return true;
  const bare = tex.replace(/\\(?:text\w*|mbox|mathrm|operatorname|begin|end)\s*\{[^{}]*\}/g, "\\t ").replace(/\\[A-Za-z]+/g, "\\");
  if (/[A-Za-z]{4}|[A-Za-z]{2,}_[A-Za-z]{2,}|(?:^|\s)[A-Za-z]{2,}\s/.test(bare)) return false;
  return /[\\^_=+<>*/|(×÷≤≥≈−]|[\w)]\s*-\s*[\w(]/.test(bare);
}

// Behind a backslash a bracket can also be meant as a plain bracket: "\[1\]", "\(optional\)".
const hasSign = (tex) => /[\\^_=+<>]/.test(tex);
const isSentence = (tex) => /[A-Za-z]{4}/.test(tex) && !hasSign(tex);

const PAIRS = [
  { open: "\\[", close: "\\]", display: true, fits: hasSign },
  { open: "\\(", close: "\\)", display: false, fits: (tex) => !isSentence(tex) },
  // Two dollar signs are also the number of a process in a shell.
  { open: "$$", close: "$$", display: true, fits: (tex) => surely(tex) && !/^[A-Za-z]{2,}$/.test(tex) },
];
const BARE = /\\begin\{((?:align|alignat|equation|gather|multline|eqnarray)\*?)\}/y;

function found(src, start, end, tex, display) {
  return { end, display, source: src.slice(start, end), node: draw(tex.trim(), display) };
}

/**
 * The formula that begins at `at`, or null. `node` is null when Eva cannot draw it: then `source`
 * is what to show.
 */
export function formulaAt(src, at) {
  if (src[at] !== "\\" && src[at] !== "$") return null;
  BARE.lastIndex = at;
  const bare = BARE.exec(src);
  if (bare) {
    const close = "\\end{" + bare[1] + "}";
    const end = src.indexOf(close, at);
    return end < 0 ? null : found(src, at, end + close.length, src.slice(at, end + close.length), true);
  }
  for (const { open, close, display, fits } of PAIRS) {
    if (!src.startsWith(open, at)) continue;
    const end = src.indexOf(close, at + 2);
    const tex = end < 0 ? "" : src.slice(at + 2, end);
    if (!tex.trim() || /[\w\\]/.test(src[at - 1] || "") || !fits(tex.trim())) return null;
    return found(src, at, end + 2, tex, display);
  }
  const inline = /\$((?:[^$\\\n\v]|\\.)+)\$/y;
  inline.lastIndex = at;
  const tex = inline.exec(src)?.[1];
  if (!tex || /^[\s{]|\s$/.test(tex) || !surely(tex)) return null;
  const end = at + tex.length + 2;
  // "H$_2$O" and "5$\times$3" stand close to their neighbours, a price or a variable never does.
  if (!/^[\\^_]/.test(tex) && (/[\w$\\]/.test(src[at - 1] || "") || /[\w${]/.test(src[end] || ""))) return null;
  return found(src, at, end, tex, false);
}

/** Whether this line is one display formula and nothing else. */
export function isFormulaLine(line) {
  if (!/^(?:\\\[|\\begin|\$\$)/.test(line)) return false;
  const formula = formulaAt(line, 0);
  return Boolean(formula?.display && formula.end === line.length);
}

/**
 * Puts each display formula that spans several lines on one, so that a "-" or "=" at the start of
 * a line makes no list or heading of it. A vertical tab keeps the place of the line break.
 */
export function joinFormulas(lines) {
  if (!lines.some((line) => /\\\[|\$\$|\\begin\{/.test(line))) return lines;
  const joined = [];
  let fenced = "";
  for (let i = 0; i < lines.length; i += 1) {
    const line = lines[i];
    const mark = /^\s*(?:>\s?)*\s*(`{3,}|~{3,})/.exec(line)?.[1] || "";
    if (mark && !fenced) fenced = mark;
    else if (mark && mark.startsWith(fenced)) fenced = "";
    const last = fenced || mark ? -1 : lastLine(lines, i);
    if (last > i) {
      const quoted = /^\s*>/.test(line);
      const rest = lines.slice(i + 1, last + 1).map((next) => (quoted ? next.replace(/^\s*>\s?/, "") : next));
      const whole = [line, ...rest].join("\v");
      if (formulaAt(whole, opening(line))) {
        joined.push(whole);
        i = last;
        continue;
      }
    }
    joined.push(line);
  }
  return joined;
}

/** Where a display formula begins in this line that does not end in it, or -1. */
function opening(line) {
  const plain = line.replace(/`[^`]*`/g, (code) => " ".repeat(code.length));
  const bracket = plain.lastIndexOf("\\[");
  if (bracket >= 0 && plain.indexOf("\\]", bracket) < 0) return bracket;
  if (plain.split("$$").length % 2 === 0) return plain.lastIndexOf("$$");
  const begin = /^\s*\\begin\{(\w+\*?)\}/.exec(plain);
  return begin && !plain.includes("\\end{" + begin[1] + "}") ? plain.indexOf("\\begin") : -1;
}

function lastLine(lines, first) {
  const at = opening(lines[first]);
  if (at < 0) return -1;
  const start = lines[first].slice(at);
  const close = start.startsWith("\\[") ? "\\]" : start.startsWith("$$") ? "$$" : "\\end{" + /\{([^}]*)\}/.exec(start)[1] + "}";
  for (let i = first + 1; i < lines.length && lines[i].trim(); i += 1) if (lines[i].includes(close)) return i;
  return -1;
}
