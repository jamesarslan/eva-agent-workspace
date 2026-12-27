// A small visual companion to an exact table. Only completed replies opt in.
import { el } from "./dom.js";

const MONTHS = "January February March April May June July August September October November December".split(" ");
const IDENTIFIER = /#|\b(?:ids?|uuid|sku|code|version|port|rank|position|step|status|zip|postal|phone|index|serial|number|tag|ip)\b/i;
const MONEY = /^(?:revenue|expenses?|profit|costs?|price|income|budget|savings)$/i;
const COUNT = /\b(?:total|amount|orders|stock|units|quantity|count|score|rating|share|margin|growth|rate|visits|users|requests|time|duration|latency|size)\b/i;
const NUMBER = /^([$€£¥])?((?:0|[1-9]\d{0,2}(?:,\d{3})+|[1-9]\d*)(?:\.\d{1,4})?)\s*(%|USD|EUR|GBP|JPY|units?|ms|s|kg|MB|GB)?$/;
const unit = value => ({ "$": "USD", "€": "EUR", "£": "GBP", "¥": "JPY" })[value] || value;
const clean = text => text.trim().replace(/^(\*\*|__)(.+)\1$/, "$2").trim();

function measure(name, cells) {
  const match = name.match(/^([\p{L} .-]+?)(?:\s*\(([\p{L}$€£¥%]+)\))?$/u);
  if (!match || IDENTIFIER.test(name) || /\b(?:year|month|day|date)\b/i.test(name)) return null;
  const declared = unit(match[2]);
  const values = [];
  let suffix;
  for (const cell of cells) {
    const parsed = cell.match(NUMBER);
    if (!parsed || (parsed[1] && parsed[3])) return null;
    const found = unit(parsed[1] || parsed[3] || "");
    if ((declared && found && declared !== found) || (suffix !== undefined && suffix !== found)) return null;
    suffix = found;
    values.push(Number(parsed[2].replaceAll(",", "")));
  }
  const units = declared || suffix;
  if (!units && ((!MONEY.test(name) && !COUNT.test(name)) || cells.every(s => /^(19|20)\d\d$/.test(s)))) return null;
  const max = Math.max(...values);
  if (max > 1e12 || max === Math.min(...values)) return null;
  return { name, values, cells, max, scale: units || (MONEY.test(name) ? "money" : null) };
}

// Equal spacing on the plot means consecutive periods. Leave gaps or shuffled dates to the table.
function periods(header, labels) {
  let numbers;
  if (/^month$/i.test(header)) {
    numbers = labels.map(label => MONTHS.findIndex(month =>
      (label.length === 3 ? month.slice(0, 3) : month).toLowerCase() === label.toLowerCase()));
  } else if (/^year$/i.test(header) && labels.every(label => /^(19|20)\d\d$/.test(label))) {
    numbers = labels.map(Number);
  } else if (/^quarter$/i.test(header) && labels.every(label => /^Q[1-4]$/i.test(label))) {
    numbers = labels.map(label => Number(label[1]));
  }
  return numbers?.every((n, i) => n >= 0 && (!i || numbers[i - 1] + 1 === n));
}

function svg(tag, attrs, text) {
  const node = document.createElementNS(document.querySelector("svg").namespaceURI, tag);
  for (const [key, value] of Object.entries(attrs)) node.setAttribute(key, value);
  if (text) node.textContent = text;
  return node;
}

function trend(labels, series) {
  const max = Math.max(...series.map(s => s.max));
  const step = 10 ** Math.floor(Math.log10(max));
  const top = Math.ceil(max / step) * step;
  const ticks = new Intl.NumberFormat("en-US", { notation: "compact", maximumSignificantDigits: 3 });
  const axis = el("div", { class: "md-chart-axis" },
    ...[top, top / 2, 0].map(n => el("span", { text: ticks.format(n) })));
  const plot = svg("svg", { class: "md-chart-plot", "aria-hidden": "true" });
  for (const y of ["0%", "50%", "100%"]) plot.append(svg("line", { x1: 0, x2: "100%", y1: y, y2: y }));
  const x = i => (100 * i / (labels.length - 1)) + "%";
  const stops = Math.min(5, labels.length - 1);
  for (let i = 0; i <= stops; i++) {
    const at = Math.round(i * (labels.length - 1) / stops);
    const label = labels[at].slice(0, /^\d/.test(labels[at]) ? 4 : 3);
    plot.append(svg("text", { x: x(at), y: "100%", dy: "1.7em", "text-anchor": i === 0 ? "start" : i === stops ? "end" : "middle" }, label));
  }
  const legend = el("div", { class: "md-chart-legend" });
  series.forEach(({ name, values, cells }, index) => {
    const key = "md-series-" + index;
    legend.append(el("span", { class: key, text: name }));
    const line = svg("g", { class: key });
    const y = i => (100 - values[i] / top * 100) + "%";
    values.forEach((_, i) => {
      if (i) line.append(svg("line", { x1: x(i - 1), y1: y(i - 1), x2: x(i), y2: y(i) }));
      const point = svg("circle", { cx: x(i), cy: y(i), r: 3 });
      point.append(svg("title", {}, labels[i] + " · " + name + " · " + cells[i]));
      line.append(point);
    });
    plot.append(line);
  });
  return [legend, el("div", { class: "md-chart-trend" }, axis, plot)];
}

function bars(labels, series) {
  // Each measure has a separate zero-based scale, including price and stock.
  return series.map(({ name, values, cells, max }, index) =>
    el("div", { class: "md-chart-bars md-series-" + index },
      el("strong", { text: name }),
      ...labels.map((label, i) => {
        const track = svg("svg", { "aria-hidden": "true" });
        track.append(svg("rect", { width: (100 * values[i] / max) + "%", height: "100%", rx: 3 }));
        return el("div", { class: "md-chart-bar" }, el("span", { text: label }), el("span", { text: cells[i] }), track);
      })));
}

export function tableChart(headers, rows) {
  if (headers.length < 2 || headers.length > 3 || rows.length < 2 || rows.length > 12) return null;
  const [header, ...names] = headers.map(clean);
  const labels = rows.map(row => clean(row[0]));
  if (!header || IDENTIFIER.test(header) || new Set(names).size !== names.length || new Set(labels).size !== labels.length ||
      [...headers, ...labels].some(s => !s || s.length > 36 || /[<>\[\]|`]/.test(s))) return null;
  const time = periods(header, labels);
  if (!time && labels.some(s => !/\p{L}/u.test(s) || /^(total|sum|average)$/i.test(s))) return null;
  if (!time && /^(month|year|quarter|date)$/i.test(header)) return null;
  const series = names.map((name, i) => measure(name, rows.map(row => clean(row[i + 1]))));
  if (series.includes(null)) return null;
  const shared = time && (series.length === 1 || (series[0].scale && series[0].scale === series[1].scale));
  if (!shared && rows.length > 8) return null;
  const summary = shared ? series.map(s =>
    `${s.name} from ${s.cells[0]} in ${labels[0]} to ${s.cells.at(-1)} in ${labels.at(-1)}`).join(". ")
    : names.join(" and ") + " by " + header + (series.length > 1 ? " on separate scales" : "");
  return el("figure", { class: "md-chart", attrs: { role: "img", "aria-label": summary + ". Exact values in the table above." } },
    ...(shared ? trend(labels, series) : bars(labels, series)));
}
