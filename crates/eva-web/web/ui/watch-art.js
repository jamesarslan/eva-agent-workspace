// Original vector artwork for Watch. An SVG underlay carries the connectors.
// Each station sits inside a native button, so the drawing is never the only
// way to read a label, select a step or follow the workflow.
function svg(tag, attributes, ...children) {
  const shape = document.createElementNS(document.querySelector("svg").namespaceURI, tag);
  for (const [name, value] of Object.entries(attributes)) shape.setAttribute(name, value);
  shape.append(...children);
  return shape;
}

const ink = "currentColor", paper = "#fffcf5", dark = "#193744", glow = "#ffd86a";
const path = (d, fill = "none", stroke = ink, width = 1.65) =>
  svg("path", { d, fill, stroke, "stroke-width": width });
const dot = (cx, cy, r, fill, stroke = "none") => svg("circle", { cx, cy, r, fill, stroke, "stroke-width": 1.7 });
const plate = (cls, box, ...children) => svg("svg", {
  class: "fa-" + cls, viewBox: box, "aria-hidden": true, focusable: false, "stroke-linecap": "round", "stroke-linejoin": "round",
}, ...children);

const symbols = {
  plan: "M5 5h10l4 4v11H5z M14 5v5h5 M9 13h7 M9 16.5h5",
  message: "M3 5q0-2 2-2h14q2 0 2 2v10q0 2-2 2h-7l-6 4v-4h-1q-2 0-2-2z M7 8h10 M7 12h6",
  approval: "M4 13Q2 3 12 3q9 0 9 8t-9 8l-6 3 .6-5Z M9 9c0-5 8-3 5 0l-2 2v1 M12 15v.1",
  build: "M8 6l-6 6 6 5 M16 6l6 6-6 5 M14 3l-4 18",
  review: "M12 2l8 3v6q0 7-8 11Q4 18 4 11V5z M8 11l3 3 5-6",
  reproduce: "M16.5 10a6.6 6.6 0 1 1-13.2 0 6.6 6.6 0 1 1 13.2 0 M15 15l6 6 M7 10h6",
  gate: "M8 3h8 M10 3v6l-6 9q-1 3 2 3h12q3 0 2-3l-6-9V3 M7 14q3-1 5 0 3 1 5 0",
  deliver: "M3 7l9-4 9 4v10l-9 4-9-4Z M3 7l9 4 9-4 M12 11v10 M8 5l9 4v4",
  intake: "M3 19V5h7l3 3h8v11Z M4 11h16",
  map: "M2 5h7v5H2z M15 14h7v5h-7z M9 7.5h6c4 0 4 4 4 6 M5 10v4q0 3 4 3h6",
  studio: "M1 8l11-6 11 6-11 6Z M1 8v8l11 6 11-6V8 M12 14v8",
  play: "M6 4l13 8-13 8Z", pause: "M8 4v16 M16 4v16",
  previous: "M6 5v14 M18 5l-9 7 9 7Z", next: "M18 5v14 M6 5l9 7-9 7Z",
  restart: "M3 10a9 9 0 1 1 2 8 M3 4v6h6",
};
const alias = new Map(Object.entries({
  spec: "plan", spec_review: "approval", check: "gate", repair: "build", proof: "reproduce",
  distil: "deliver", guard: "review", guardrails: "review", reviewers: "review",
}));
const keyFor = name => alias.get(name) || (Object.hasOwn(symbols, name) ? name : "plan");
export function flowIcon(name) {
  const glyph = path(symbols[keyFor(name)], name === "play" ? ink : "none");
  return plate("glyph", "0 0 24 24", glyph);
}

// Two slightly offset ink strokes keep the outline legible without a heavy
// rectangle. Station names and descriptions never enter SVG markup.
export function sketch(index) {
  const n = index % 3;
  const frame = plate("sketch", "0 0 152 98",
    path("M12 3 Q72 " + (n + 1) + " 140 3 Q149 3 149 13 Q151 45 149 86 Q149 95 138 95 L13 96 Q2 96 3 85 Q1 49 3 13 Q3 2 13 3Z",
      "var(--fa-node)", "var(--fa-line)", 1.5),
    path("M6 5 Q76 1 139 4 Q151 3 148 15 M147 86 Q150 97 136 94 Q69 97 12 94 Q1 94 4 84 L2 16",
      "none", "var(--fa-line)", .85));
  frame.setAttribute("preserveAspectRatio", "none");
  return frame;
}

// Each small illustration is built from a handful of paths and an isometric
// ceramic base. The role changes the object on the base, not its progress.
function model(type, tint, paint, edge) {
  switch (type) {
    case "build":
      return [
        path("M32 57l5-38q1-3 4-2l41 11q2 1 2 4l-6 36-32 8Z", paint),
        path("M30 59l5-38q0-3 4-2l40 11q2 0 2 3l-6 36Z", paper),
        path("M35 55l4-31 37 10-5 30Z", dark),
        path("M45 37l5 5-6 3M53 48l10 3", "none", glow, 2.8),
        path("M30 58l45 11-17 10-43-13v-3Z", edge),
        path("M30 55l45 12-17 9-43-13Z", paper),
        path("M34 59l31 9-6 3-32-9Z", tint, "none"),
        path("M37 67l7 2", "none", paint),
      ];
    case "approval":
    case "message":
      return [
        path("M24 33l27-19 27 9v39L24 74Z", paint),
        path("M32 56V19l33-8q3-1 3 2v40Z", paper),
        type === "approval" ? path("M44 28c0-8 16-11 12-2-2 4-6 3-6 9M50 40v.3", "none", paint, 3.5) :
          path("M39 27l20-5M39 33l15-4", "none", paint, 2.5),
        path("M24 33l25 16q2 1 4-1l25-25v39L24 74Z", tint),
        path("M24 74l24-27q2-3 6-1l24 16Z", paint),
        dot(51, 49, 5, glow, ink),
      ];
    case "gate":
      return [
        path("M42 20v17L27 57q-6 10 5 14l32 2q11-1 6-12L56 37V20Z", paper),
        path("M37 49q5-4 13-1t10-1l8 16q2 6-5 6l-29-2q-7-1-3-7Z", paint, "none"),
        path("M38 20l22 2v-6l-22-2Z", tint),
        dot(49, 54, 2, paper), dot(56, 61, 3, glow), dot(41, 62, 2, paper),
        dot(53, 8, 3, tint, ink), dot(64, 5, 1.5, paint), path("M37 58l-2 4", "none", paper, 2.4),
      ];
    case "review":
      return [
        path("M23 27l28-16 27 4v26q-1 17-28 33Q26 68 23 48Z", edge),
        path("M23 27l24-15 26 6v24Q70 59 47 74 25 68 23 48Z", paint),
        path("M29 30l18-11 20 4v18Q66 53 47 67 31 62 29 47Z", tint, paper, 2),
        path("M36 42l9 8 15-21", "none", ink, 5),
      ];
    case "deliver":
    case "intake":
      return [
        path("M22 30l27-12 30 10v34L52 76 22 64Z", paint),
        path("M52 43l27-15v34L52 76Z", edge),
        path("M22 30l27-12 30 10-27 15Z", tint),
        path("M34 25l9-4 28 11v14l-8 4V36Z", paper),
        path("M28 52l12 5v8l-12-5Z", paper, "none"),
        path("M72 12l4-6M80 17l7-1M65 11l-2-6", "none", paint, 2.4),
      ];
    default:
      return [
        path("M25 67V23l38-10 6 3 1 48-39 9Z", paint),
        path("M30 73V26l39-10v48Z", paper),
        path("M36 35l23-6 M36 41l16-4 M36 60l21-5", "none", edge, 2.5),
        path("M36 52l8-8 6 3 10-10", "none", paint, 2.6),
        ...(type === "reproduce" ? [dot(60, 42, 14, tint, ink),
          path("M69 53l12 13", "none", ink, 7), path("M69 53l12 13", "none", paint, 4),
          path("M52 41q0-7 9-7", "none", paper, 3)] :
          [path("M56 19l10-15 6 4-10 14-7 4Z", paint), path("M65 6l5 4")]),
      ];
  }
}
export function station(name) {
  const type = keyFor(name);
  const [tint, paint, edge] = ["approval", "deliver", "message"].includes(type) ? ["#ffe3b8", "#ffaa55", "#d97735"] :
    ["build", "reproduce"].includes(type) ? ["#c4d9fd", "#77a6f2", "#4c70ad"] :
    type === "review" ? ["#d6cffd", "#9884e8", "#6656a6"] : ["#c4eeeb", "#49b3a5", "#32857d"];
  const surface = plate("station", "0 0 100 100",
    svg("ellipse", { cx: 50, cy: 80, rx: 42, ry: 13, fill: "var(--fa-shadow)" }),
    path("M5 66v7q0 3 6 5l34 13q5 2 10 0l34-13q6-2 6-5v-7Z", edge),
    path("M10 62l35-13q5-2 10 0l35 13q10 4 0 8L55 84q-5 2-10 0L10 70q-10-4 0-8Z", paper),
    path("M21 66l29-11 29 11-29 12Z", tint, "none"),
    dot(75, 79, 1.7, glow),
    svg("g", { class: "fa-object" }, ...model(type, tint, paint, edge)));
  surface.setAttribute("color", "#233641");
  return surface;
}

function connection(a, b, flow, stack, studio) {
  // Main routes run along the reading direction. A reply can skip visible
  // messages. Route these in the margins rather than drawing over a label.
  const across = a.row === b.row || (flow.kind === "example" && !stack);
  let d, x, y, angle;
  if (!across && a.row > b.row) {
    // A repair pass can lead back to a build. Both endpoints face the
    // intervening gap so the arrow cannot hide beneath the earlier step.
    const side = Math.sign(a.cx - b.cx);
    x = b.cx + side * b.half * .58;
    y = b.bottom + 5;
    angle = -90;
    const start = a.cx - side * a.half * .58, bend = (a.top - y) * .63;
    d = "M" + start + " " + a.top + "C" + start + " " + (a.top - bend) + " " +
      x + " " + (y + bend) + " " + x + " " + y;
  } else if (flow.kind !== "example" && across && Math.abs(a.col - b.col) > 1) {
    const top = a.top - 16;
    x = b.cx; y = b.top - 3; angle = 90;
    d = "M" + a.cx + " " + a.top + "V" + top + "H" + x + "V" + y;
  } else if (Math.abs(a.row - b.row) > 1) {
    const side = Math.max(5, a.pad - 7);
    x = b.cx; y = b.top - 3; angle = 90;
    d = "M" + a.cx + " " + a.bottom + "v13H" + side + "V" + (b.top - 13) + "H" + x + "V" + y;
  } else if (across) {
    const dir = b.cx > a.cx ? 1 : -1;
    const start = a.cx + dir * a.half;
    x = b.cx - dir * (b.half + 4); y = b.cy; angle = dir === 1 ? 0 : 180;
    const curve = (x - start) * .53;
    d = "M" + start + " " + a.cy + "C" + (start + curve) + " " + (a.cy - 2) + " " +
      (x - curve) + " " + (y + 1) + " " + x + " " + y;
  } else {
    x = b.cx; y = b.top - 4; angle = 90;
    const bend = (y - a.bottom) * .57;
    d = "M" + a.cx + " " + a.bottom + "C" + (a.cx + 1) + " " + (a.bottom + bend) + " " +
      (x - 1) + " " + (y - bend) + " " + x + " " + y;
  }
  const route = svg("g", { class: "fa-route", "data-state": b.state, "data-to": b.id, "data-from": a.id });
  if (studio) route.append(path(d, "none", "var(--fa-track)", 6));
  route.append(path(d), svg("g", { transform: "translate(" + x + " " + y + ") rotate(" + angle + ")" },
    path("M-7 -4L0 0 -7 4", "none", ink, 2)));
  return route;
}

let paperId = 0;
function printedGrid(lines, studio) {
  const id = "watch-paper-" + (++paperId);
  const tile = svg("pattern", { id, width: studio ? 64 : 19, height: studio ? 27 : 19, patternUnits: "userSpaceOnUse" },
    studio ? path("M0 0L64 27 M64 0L0 27", "none", "var(--fa-grid)", .7) : dot(9, 9, .92, "var(--fa-grid)"));
  lines.append(svg("defs", {}, tile), svg("rect", { width: "100%", height: "100%", fill: "url(#" + id + ")" }));
}

export function layoutFlow(sheet, flow, studio) {
  const width = sheet.clientWidth, count = flow.nodes.length;
  if (!width || !count) return;
  const stack = width < 756, phone = width < 510;
  const example = flow.kind === "example";
  const fit = flow.kind === "batch" ? Math.min(5, Math.max(2, Math.floor(width / 204))) :
    Math.min(7, Math.max(2, Math.floor(width / (phone ? 124 : 172))));
  const cols = example ? stack ? 2 : 5 : Math.ceil(count / Math.ceil(count / fit));
  const buttons = [...sheet.querySelectorAll(".fa-node")];
  const focus = sheet.contains(document.activeElement) && document.activeElement;
  sheet.classList.toggle("is-stack", stack);
  sheet.classList.toggle("is-phone", phone);
  // CSS lays out the real buttons. Reverse every other row so consecutive
  // steps always touch and the map never needs a horizontal scrollbar.
  if (!example && (Number(sheet.dataset.columns) !== cols || !sheet.querySelector(".fa-lane"))) {
    const lanes = [];
    for (let i = 0; i < count; i += cols) {
      const row = document.createElement("div");
      row.className = "fa-lane";
      row.append(...buttons.slice(i, i + cols));
      lanes.push(row);
    }
    sheet.replaceChildren(...lanes);
  }
  sheet.dataset.columns = cols;
  const points = new Map(), height = sheet.clientHeight;
  const tight = buttons[0].offsetWidth < 125;
  sheet.classList.toggle("is-tight", tight);
  const sheetTop = studio && sheet.getBoundingClientRect().top;
  flow.nodes.forEach(({ id, state }, i) => {
    const node = buttons[i];
    const left = node.offsetLeft, top = node.offsetTop, w = node.offsetWidth, h = node.offsetHeight;
    const row = Math.floor(i / cols), col = row % 2 ? cols - i % cols - 1 : i % cols;
    // Actor labels can change the illustration height. Join the platform at
    // y=66 on its square viewBox, keeping tracks clear of the text below it.
    const art = studio && node.querySelector(".fa-station").getBoundingClientRect();
    const side = art && Math.min(art.width, art.height);
    points.set(id, { id, row, col, top, pad: phone ? 10 : 20, state, cx: left + w / 2,
      cy: art ? art.top - sheetTop + art.height / 2 + side * .16 : top + h / 2,
      half: art ? side * .48 : w * .49, bottom: top + h });
  });
  const lines = plate("lines", "0 0 " + width + " " + height);
  printedGrid(lines, studio);
  for (const link of flow.links) {
    const a = points.get(link.from), b = points.get(link.to);
    if (a && b) lines.append(connection(a, b, flow, stack, studio));
  }
  sheet.querySelector(".fa-lines")?.remove();
  sheet.prepend(lines);
  if (focus && focus !== document.activeElement) focus.focus({ preventScroll: true });
}
