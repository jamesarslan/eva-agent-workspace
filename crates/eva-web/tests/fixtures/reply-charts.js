(async () => {
  const { renderMarkdown } = await import("/ui/markdown.js");
  const q = (s, root = document) => root.querySelector(s);
  const all = (s, root) => [...root.querySelectorAll(s)];
  const check = (v, why) => { if (!v) throw Error(why + " at " + innerWidth + "px"); };
  const wait = async (probe, why) => {
    const until = performance.now() + 6000;
    while (!probe()) {
      check(performance.now() < until, "missing " + why);
      await new Promise(resolve => requestAnimationFrame(resolve));
    }
    return probe();
  };
  const trend = `| Month | Revenue (USD) | Expenses (USD) |
|---|---:|---:|
| January | 12,400 | 8,200 |
| February | 15,800 | 9,100 |
| March | 14,200 | 8,700 |
| April | 21,600 | 11,300 |
| May | 26,900 | 12,500 |
| June | 32,400 | 14,200 |`;
  const products = `| Product | Price (USD) | Stock (units) |
|---|---:|---:|
| Wireless Headphones | 129.99 | 42 |
| Mechanical Keyboard | 89.99 | 28 |
| Gaming Mouse | 49.99 | 65 |
| USB-C Hub | 34.99 | 120 |`;
  const text = "## Demo Shop\n\n" + trend + "\n\n" + products;
  const charts = content => renderMarkdown(content, { charts: true });
  check(!q(".md-chart", renderMarkdown(text)), "ordinary Markdown got a chart");
  for (const bad of [trend.replace("March", "January"), trend.replace("January", "Missing"),
    products.replace("42", "pending"), products.replace("129.99", "99 | extra"), products.replace("42", "-2"),
    "| Plan | Price |\n|--|--|\n| A | $25 |\n| B | €40 |",
    "| Service | Port |\n|--|--|\n| A | 80 |\n| B | 443 |",
    "| Name | Client ID |\n|--|--|\n| A | 101 |\n| B | 102 |",
    "| Product | Order |\n|--|--|\n| A | 101 |\n| B | 102 |",
    "| Release | Count |\n|--|--|\n| A | 2024 |\n| B | 2025 |",
    "| Product | Price |\n|--|--|\n| A | 0 |\n| B | 0 |"]) {
    check(!q(".md-chart", charts(bad)), "chart on ambiguous data " + bad);
  }
  check(!q(".md-chart-trend", charts(trend.replace("Expenses (USD)", "Margin (%)"))), "shared incompatible scales");
  check(!q(".md-chart-trend", charts(trend.replace("Expenses (USD)", "Expenses EUR"))), "assumed identical currencies");
  check(all(".md-chart", charts([text, text].join("\n\n"))).length === 3, "chart cap");
  const inspect = root => {
    const [lines, bars] = all(".md-chart", root);
    check(lines && bars && all(".md-table", root).length === 2, "original tables");
    check(all(".md-table tbody tr", root).length === 10 && q("tbody", root).textContent.includes("12,400"), "exact rows");
    for (const chart of [lines, bars]) {
      const box = chart.getBoundingClientRect();
      check(chart.scrollWidth <= chart.clientWidth + 1 && box.width > 145 && box.right <= innerWidth && box.left >= 0, "chart overflow");
      check(chart.getAttribute("role") === "img" && chart.getAttribute("aria-label")?.includes("table above"), "chart description");
      check(!q("img, a, button, script, foreignObject", chart), "chart introduced actions or remote content");
    }
    check(lines.getAttribute("aria-label").includes("32,400") && lines.getAttribute("aria-label").includes("Expenses"), "accessible endpoints");
    const series = all(".md-chart-plot g", lines);
    check(series.length === 2 && series.every(group => all("circle", group).length === 6), "both lines and all months");
    check(getComputedStyle(q("line", series[0])).strokeDasharray !== getComputedStyle(q("line", series[1])).strokeDasharray, "color alone distinguishes the lines");
    const ticks = all(".md-chart-plot text", lines);
    check(ticks[0].textContent === "Jan" && ticks.at(-1).textContent === "Jun", "time labels");
    const boxes = ticks.map(tick => tick.getBoundingClientRect());
    check(boxes.every((b, i) => !i || boxes[i - 1].right <= b.left), "overlapping time labels");
    const [price, stock] = all(".md-chart-bars", bars);
    check(price.textContent.includes("129.99") && stock.textContent.includes("Stock (units)"), "bar labels");
    const widths = group => all("rect", group).map(rect => Number.parseFloat(rect.getAttribute("width")));
    check(widths(price)[0] === 100 && widths(stock)[0] === 35 && widths(stock)[3] === 100, "independent scales");
  };
  const original = window.fetch;
  let stream;
  window.fetch = async (input, init) => {
    const url = new URL(input.url || input, location.href);
    check(url.origin === location.origin, "external fetch");
    if (url.pathname.endsWith("/stream") && url.pathname.includes("/chat/")) {
      return new Response(new ReadableStream({ start(controller) { stream = controller; } }),
        { headers: { "content-type": "text/event-stream" } });
    }
    const response = await original(input, init);
    if (url.pathname !== "/api/local/work-sessions/ws_work1") return response;
    const work = await response.json();
    work.events.find(e => e.kind === "assistant_text").payload.text = text;
    work.events.filter(e => e.kind === "text_delta").forEach((e, i) => { e.payload.delta = i ? "\n" : trend; });
    return Response.json(work);
  };
  try {
    await wait(() => q("#chat-send-btn:enabled"), "chat");
    q("#chat-input").value = trend;
    q("#chat-input").dispatchEvent(new Event("input", { bubbles: true }));
    q("#chat-send-btn").click();
    await wait(() => stream && q("#chat-streaming-body"), "stream");
    const emit = (event, data) => stream.enqueue(new TextEncoder().encode("event: " + event + "\ndata: " + JSON.stringify(data) + "\n\n"));
    emit("delta", { delta: text });
    await wait(() => q("#chat-streaming-body .md-table"), "live table");
    check(!q(".chat-view .md-chart"), "chart while typing or on user text");
    emit("reply", { reply: { id: 789, sender: "assistant", content: text } });
    stream.close();
    inspect(await wait(() => q(".chat-bubble.md-body:has(.md-chart)"), "finished chart"));
    location.hash = "#/work/s/ws_work1";
    inspect(await wait(() => q(".work-assistant-msg:has(.md-chart)"), "Work chart"));
    check(q(".work-assistant-msg.is-typing .md-table") && !q(".work-assistant-msg.is-typing .md-chart"), "Work live table");
    return "ok";
  } finally { window.fetch = original; }
})()
