(async () => {
  const { renderMarkdown } = await import("/ui/markdown.js");
  const check = (ok, message) => { if (!ok) throw Error(message); };
  const draw = (text) => {
    const box = document.createElement("div");
    box.append(renderMarkdown(text, { breaks: true }));
    return box;
  };
  const shape = (node) => {
    const name = node.localName;
    const inside = [...node.children].map(shape).filter(Boolean).join(" ");
    return name === "mspace" ? "" : inside ? name + "(" + inside + ")" : node.textContent;
  };

  // What the model wrote, and how it is put together.
  const formulas = {
    "$1$": "math(1)",
    "$x$": "math(x)",
    "$\\frac{a}{b}$": "math(mfrac(a b))",
    "$\\frac12$": "math(mfrac(1 2))",
    "\\(\\sqrt[3]{x+1}\\)": "math(mroot(mrow(x + 1) 3))",
    "$x_1^2 + y'$": "math(msubsup(x 1 2) + msup(y ′))",
    "$-3 \\le x < 1{,}5$": "math(− 3 ≤ x < 1 , 5)",
    "$\\sum_{i=1}^{n} i$": "math(munderover(∑ mrow(i = 1) n) i)",
    "$\\int_0^\\infty e^{-x}\\,dx$": "math(msubsup(∫ 0 ∞) msup(e mrow(− x)) d x)",
    "$\\left( \\frac{a}{b} \\right)^2$": "math(msup(mrow(( mfrac(a b) )) 2))",
    "$\\mathbb{R}^n \\to \\mathbf{v}$": "math(msup(ℝ n) → 𝐯)",
    "$5 \\text{ apples and } 3$": "math(5 \u00a0apples and\u00a0 3)",
    "$\\lim_{x \\to 0} \\sin x$": "math(munder(lim mrow(x → 0)) sin x)",
    "H$_2$O": "math(msub(mrow 2))",
    "$\\overline{AB} \\perp \\vec{v}$": "math(mover(mrow(A B) ‾) ⊥ mover(v →))",
  };
  for (const [text, want] of Object.entries(formulas)) {
    const box = draw(text);
    const got = [...box.querySelectorAll("math")].map(shape).join(" ");
    if (text !== "H$_2$O") check(got === want, text + " became " + got);
    else check(box.textContent === "H$_2$O" && !got, "an index without its letter stays as it is: " + box.textContent);
    check(!got || [...box.querySelectorAll("math, math *")].every((n) => n.namespaceURI.endsWith("MathML") && !n.hasAttribute("style")), "MathML without styles");
  }

  // Money, variables, patterns and sentences stay as they are.
  for (const text of [
    "It costs $5 and $10.", "$5-$10, $5/$10 or US$5", "$HOME/bin:$PATH", "${A}_${B}", "$PATH$", "$my_var$", "from $5/mo to 10$",
    "a $ b $ c", "$x and $y", "echo $$ and $$", "$1,$2", "Pay $20 (was $30), save $10!", "$5*2 = $10", "costs $",
  ]) {
    const box = draw(text);
    check(!box.querySelector("math") && box.textContent === text, text + " became " + box.textContent);
  }
  check(draw("`$x$` and `\\(y\\)`").querySelectorAll("code").length === 2 && !draw("```\n$$\nx\n$$\n```").querySelector("math"), "code");
  check(draw("\\[1\\] and \\(optional\\) and \\$5").textContent === "[1] and (optional) and $5", "escaped signs");

  // Something unknown leaves the whole formula as it was written.
  for (const text of ["$\\unknown{x}^2$", "$\\frac{a}{b$", "$x^2^3$", "$" + "{".repeat(300) + "x" + "}".repeat(300) + "^2$"]) {
    const box = draw(text);
    check(!box.querySelector("math") && box.textContent === text, text.slice(0, 40) + " became " + box.textContent.slice(0, 60));
  }
  let box = draw("\\[\nx = \\unknown{1} \\\\\n- 3\n\\]");
  check(!box.querySelector("math, ul") && box.textContent === "\\[x = \\unknown{1} \\\\- 3\\]" && box.querySelectorAll("br").length === 3, "lines of an unknown formula: " + box.textContent);

  // Formulas on lines of their own.
  box = draw("So:\n\\[\nx\n= 1\n- 2\n\\]\nThen");
  check(box.querySelectorAll("p").length === 3 && box.querySelector("math").getAttribute("display") === "block" && !box.querySelector("ul, br"), "several lines");
  box = draw("1. One\n   $$\n   \\boxed{96}\n   $$\n2. Two\n> $$a\n> +b$$");
  check(box.querySelectorAll("ol > li").length === 2 && box.querySelector("li .md-math-box")?.textContent === "96" && box.querySelector("blockquote math"), "in a list and a quote");
  box = draw("\\begin{align*}\na &= b + c \\\\\n&= d\n\\end{align*}");
  check(box.querySelectorAll("mtr").length === 2 && box.querySelectorAll("mtd").length === 4, "aligned lines");
  box = draw("$$f(x) = \\begin{cases} 1 & \\text{if } x > 0 \\\\ 0 & \\text{otherwise} \\end{cases}$$ and $\\begin{pmatrix} 1 & 2 \\\\ 3 & 4 \\end{pmatrix}$");
  check(box.querySelectorAll("mtable").length === 2, "cases and a matrix");
  check(draw("| a | b |\n|-|-|\n| **$\\boxed{96}$** | $x^2$ |").querySelectorAll("td math").length === 2, "in a table and in bold");
  box = draw("Half of it:\n$$\nx = 1\n\n- a list\n- goes on");
  check(!box.querySelector("math") && box.querySelectorAll("li").length === 2, "a formula that is still arriving");

  // On a phone a long formula moves in its own box, not the page.
  box = draw("$$" + "a_1 + b_2 + ".repeat(40) + "c$$ and \\(" + "x + ".repeat(60) + "y\\)");
  box.className = "md-body";
  box.style.width = "300px";
  document.body.append(box);
  check([...box.querySelectorAll(".md-formula, .md-math")].every((f) => f.getBoundingClientRect().width <= 300 && f.scrollWidth > 300), "long formulas scroll");
  box.remove();
  return "ok";
})()
