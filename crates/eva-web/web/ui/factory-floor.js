// The workshop is a view of the same rows as the list. Only occupied desks move.
// All coordinates are integer pixels. The room is painted once per layout.
const INK = "#313749";
const PAPER = "#fff8de";
const COPPER = "#bd6945";
const SHADOW = "#57343932";
const TEAL = "#137773";
const CORAL = "#d4554c";
const STATUS = {
  active: ["#92efc7", "#176d60"],
  waiting: ["#ffd76c", "#804127"],
  queued: ["#cddbf1", "#374962"],
  paused: ["#d9baf9", "#5a3978"],
  done: ["#a0e9fe", "#1a526a"],
  failed: ["#ff9286", "#7d2d3e"],
  idle: ["#e1e6e5", "#52596e"],
};

// A tiny raised enamel cap, shell and underside for each of the different crews.
const SHELLS = [
  ["#a1f2de", "#45bbae", "#2d807f"],
  ["#ffe1a3", "#f7a351", "#bf5a38"],
  ["#d0d5ff", "#9998ef", "#6f67bb"],
  ["#ffcfbe", "#fd8977", "#b54350"],
  ["#e1f3a5", "#aac965", "#51855e"],
  ["#addefa", "#67b8e3", "#3779a5"],
];
const NUMERALS = [
  "75557", "26227", "71747", "71717", "55711",
  "74717", "74757", "71111", "75757", "75717",
];

function brush(canvas) {
  const ctx = canvas.getContext("2d");
  ctx.imageSmoothingEnabled = false;
  function box(x, y, w, h, color) {
    ctx.fillStyle = color;
    ctx.fillRect(x, y, w, h);
  }
  function round(x, y, w, h, color, corner = 1) {
    box(x + corner, y, w - 2 * corner, h, color);
    box(x, y + corner, w, h - 2 * corner, color);
  }
  // An oblique plane, seen a little from the right.
  function top(x, y, w, depth, color) {
    for (let k = 0; k < depth; k++) box(x - Math.floor(k / 2), y + k, w, 1, color);
  }
  function shadow(x, y, w) {
    box(x + 2, y, w - 4, 5, SHADOW);
    box(x, y + 1, 2, 3, SHADOW);
    box(x + w - 2, y + 1, 2, 3, SHADOW);
  }
  function dotLine(x, y, points, color) {
    for (const [a, b] of points) box(x + a, y + b, 1, 1, color);
  }
  return { ctx, box, round, top, shadow, dotLine };
}

function plant(p, x, y, scale = 1) {
  const { box, top, shadow } = p;
  const leaf = (a, b, w, h, c) => box(x + a * scale, y + b * scale, w * scale, h * scale, c);
  shadow(x - 7 * scale, y - 2, 12 * scale);
  leaf(-4, -7, 8, 7, "#894d4a");
  leaf(-3, -6, 6, 5, "#e38754");
  leaf(-3, -6, 1, 4, "#ffc586");
  leaf(-5, -8, 10, 2, "#f7ad72");
  leaf(-4, -9, 8, 1, "#814640");
  leaf(0, -16, 1, 8, "#266856");
  for (const [side, level, height] of [[-1, -14, 4], [1, -15, 5], [-1, -10, 3], [1, -10, 3]]) {
    for (let j = 0; j < height; j++) {
      leaf(side * (j + 1) - 1, level - j, 3, 3, "#307562");
      leaf(side * (j + 1) - 1, level - j - 1, 3, 2, j === height - 1 ? "#afd875" : "#62af74");
    }
  }
  top(x - scale, y - 20 * scale, 2 * scale, 4 * scale, "#64b26e");
}

function windowBay(p, x, w, offset) {
  const { box, round, dotLine } = p;
  box(x - 2, 5, w + 4, 33, "#a9715a");
  box(x, 6, w, 30, "#418597");
  box(x + 1, 7, w - 2, 28, "#87d6e8");
  box(x + 1, 19, w - 2, 16, "#afe2e5");
  box(x + 1, 24, w - 2, 10, "#ffe9ba");
  if (offset === 1) round(x + w - 21, 10, 10, 10, "#fff5b6", 2);
  for (const [a, b] of [[5, 14], [Math.floor(w / 2) + 2, 18]]) {
    round(x + a, b, 18, 3, "#fff8df");
    round(x + a + 5, b - 2, 8, 4, "#fff8df");
  }
  // A skyline of rooftops, aerials and tiny sunlit panes.
  for (let i = 1; i < w - 8; i += 7) {
    const roof = 19 + (i * 3 + offset * 4) % 11;
    const tone = (i + offset) % 2 ? "#79aebb" : "#6698ae";
    box(x + i, roof, 7, 35 - roof, tone);
    box(x + i + 1, roof - 2, 3, 2, tone);
    box(x + i, roof, 2, 35 - roof, "#98c4c6");
    dotLine(x + i, roof, [[3, 2], [5, 2], [3, 4]], "#c7e4dc");
  }
  for (let i = 1; i < w - 8; i += 9) {
    round(x + i, 29 + i % 4, 8, 5, "#519e89");
    box(x + i + 2, 29 + i % 4, 4, 2, "#a3c97c");
  }
  for (let i = 1; i < 3; i++) {
    const a = x + Math.floor(w * i / 3);
    box(a, 6, 3, 30, "#9a644f");
    box(a, 6, 1, 30, "#ffe3ac");
  }
  box(x, 12, w, 2, "#aa7860");
  box(x - 4, 36, w + 8, 4, "#8f5643");
  box(x - 4, 36, w + 8, 2, "#ffd190");
  box(x - 2, 40, w + 5, 2, SHADOW);
}

function cabinet(p, x, y) {
  const { box, round, shadow } = p;
  shadow(x - 2, y - 3, 26);
  round(x, y - 28, 22, 28, "#734442");
  box(x + 1, y - 27, 20, 25, "#b46447");
  box(x, y - 28, 22, 2, "#ffd79c");
  for (let i = 0; i < 3; i++) {
    const top = y - 25 + i * 8;
    box(x + 2, top, 18, 7, INK);
    box(x + 3, top + 1, 15, 1, "#5e6370");
    box(x + 4, top + 3, 2, 2, i === 1 ? "#ffe39b" : "#93eacb");
    for (let j = 0; j < 4; j++) box(x + 10 + j * 2, top + 3, 1, 2, "#7b98a1");
  }
}

function light(p, x, y) {
  const { box, round } = p;
  box(x, 0, 1, y, "#574452");
  box(x - 2, y - 2, 5, 3, "#633d40");
  round(x - 5, y, 11, 6, "#81433a");
  round(x - 4, y, 9, 4, "#de7b47");
  box(x - 6, y + 3, 13, 2, "#663d36");
  box(x - 5, y + 5, 11, 1, "#ffcb6b");
  round(x - 2, y + 6, 5, 3, "#fff4b1");
  for (let k = 0; k < 18; k++) {
    box(x - 5 - Math.floor(k / 2), y + 6 + k, 11 + 2 * Math.floor(k / 2), 1, "#ffffb424");
  }
}

function room(p, w, h, compact, desks) {
  const { box, round, top, shadow } = p;
  const middle = Math.floor(w / 2);
  box(0, 0, w, 50, "#f5cf9f");
  for (let y = 4; y < 46; y += 6) {
    box(0, y, w, 1, "#edc396");
    for (let x = (y % 4 ? 5 : 15); x < w; x += 20) box(x, y - 5, 1, 5, "#edc396");
  }
  box(0, 0, w, 4, "#8b5146");
  box(0, 4, w, 1, "#c98866");
  box(0, 44, w, 6, "#985443");
  box(0, 44, w, 2, "#e7a46d");
  const bay = compact ? 56 : 76;
  for (const [i, x] of [middle - bay - 25, middle + 25].entries()) windowBay(p, x, bay, i);
  for (const x of [middle - 19, middle + 14]) {
    box(x, 0, 5, 46, "#925345");
    box(x + 1, 0, 3, 45, "#cf8353");
    box(x + 1, 4, 3, 1, "#70403e");
  }
  // Mechanical wall clock.
  round(middle - 10, 11, 21, 21, "#b57555", 4);
  round(middle - 9, 10, 19, 19, INK, 4);
  round(middle - 7, 12, 15, 15, PAPER, 3);
  box(middle, 13, 1, 2, "#806151");
  box(middle, 24, 1, 2, "#806151");
  box(middle - 6, 19, 2, 1, "#806151");
  box(middle + 5, 19, 2, 1, "#806151");
  for (let i = 0; i < 5; i++) {
    box(middle + i, 19 - Math.floor(i / 2), 1, 2, INK);
    if (i < 3) box(middle - i, 19 - i, 2, 1, INK);
  }
  box(middle, 19, 2, 2, CORAL);
  // Bookcases are confined to the wide layout.
  if (!compact) {
    for (const x of [13, w - 72]) {
      box(x, 8, 59, 35, "#aa7152");
      for (let i = 0; i < 2; i++) {
        const y = 10 + i * 16;
        box(x + 2, y, 55, 14, "#764846");
        for (let j = 0; j < 9; j++) {
          const height = 7 + (j + i * 4) * 5 % 7;
          const sx = x + 3 + j * 4;
          box(sx, y + 14 - height, 3, height, ["#5cb9a7", "#ffcb73", "#e78663", "#a9b79b", "#7e9cbe"][(x + j + i) % 5]);
          box(sx, y + 15 - height, 3, 1, "#f4e3b2");
        }
        box(x + 41, y + 6, 14, 8, "#ddb081");
        box(x + 40, y + 5, 16, 2, "#efcc9a");
        box(x + 46, y + 8, 5, 2, "#835145");
        box(x - 1, y + 14, 61, 2, "#ffc48a");
      }
    }
  }
  for (const x of [middle - bay - 16, middle + bay + 16]) plant(p, x, 36);
  for (const x of [middle - bay - 34, middle + bay + 34]) light(p, x, 9);
  // Staggered boards, subtle seams, knots and bands of sunlight.
  box(0, 50, w, h - 50, "#d29467");
  for (let y = 50; y < h; y += 8) {
    let n = 0;
    for (let x = -((y * 9) % 47); x < w; x += 47) {
      const color = ["#edb884", "#eebd8a", "#f2c08b", "#ebb584"][(y / 2 + n++ * 3 + Math.floor(y / 8)) % 4];
      top(x, y, 46, 7, color);
      box(x + 8, y + 3, 8, 1, "#e5aa76");
      box(x + 24, y + 5, 14, 1, "#f6ca92");
    }
  }
  for (let i = 0; i < 2; i++) {
    top(middle - bay - 21 + i * (bay + 50), 50, bay - 6, 38, "#fff3b23a");
  }
  box(0, 50, w, 3, SHADOW);
  if (!compact) {
    for (const y of [83, h - 20]) {
      cabinet(p, 3, y);
      plant(p, w - 16, y + 1, 2);
    }
    plant(p, 14, 55);
    cabinet(p, w - 26, 113);
    // Spare parcels awaiting dispatch.
    for (const x of [3, 13]) {
      shadow(x - 1, 111, 12);
      box(x, 105, 10, 8, "#aa6743");
      top(x + 2, 101, 9, 5, "#ffcf87");
      box(x + 4, 105, 2, 8, "#f4b65d");
    }
  }
  // Desk mats and empty seats stay in place when a job moves out.
  for (const { x, y } of desks) {
    top(x - 36, y - 13, 78, 24, "#a46b54");
    top(x - 35, y - 12, 76, 22, "#d98a5c");
    top(x - 33, y - 10, 72, 18, "#e9ab77");
  }
  // A low conveyor along the front edge.
  box(0, h - 11, w, 11, "#593f45");
  box(0, h - 10, w, 1, "#f7b380");
  box(0, h - 8, w, 6, "#616477");
  for (let x = -3; x < w; x += 10) {
    box(x, h - 8, 2, 6, "#3b3e50");
    box(x + 2, h - 8, 1, 6, "#8c8a93");
    box(x + 6, h - 2, 2, 1, "#cf9872");
  }
}

function worker(p, x, y, palette, state, time) {
  const { box, round, shadow } = p;
  const [cap, shell, shade] = palette;
  const [signal] = STATUS[state];
  const typing = state === "active" ? time % 4 : 0;
  const bob = typing === 1 || (state === "waiting" && time % 14 < 3) ? -1 : 0;
  const head = y - 34 + bob;
  shadow(x - 13, y, 24);
  // Wheels, backrest, overalls.
  round(x - 10, y - 14, 17, 16, INK, 2);
  round(x - 9, y - 12, 13, 10, "#506071", 2);
  box(x - 14, y, 21, 2, INK);
  box(x - 13, y + 2, 4, 2, INK);
  box(x + 2, y + 2, 4, 2, INK);
  round(x - 7, y - 18 + bob, 16, 15, INK, 2);
  round(x - 6, y - 16 + bob, 14, 11, shade, 2);
  box(x - 4, y - 14 + bob, 10, 6, shell);
  box(x, y - 13 + bob, 4, 2, cap);
  // Antenna and enamel head.
  box(x - 3, head - 4, 2, 5, INK);
  round(x - 5, head - 7, 6, 5, INK);
  box(x - 4, head - 6, 4, 3, typing === 2 ? PAPER : signal);
  round(x - 12, head, 25, 19, INK, 3);
  round(x - 10, head + 1, 21, 17, shell, 2);
  box(x - 8, head + 1, 16, 2, cap);
  box(x - 10, head + 3, 2, 10, cap);
  box(x - 10, head + 14, 19, 2, shade);
  box(x - 8, head + 16, 16, 2, shade);
  round(x - 6, head + 4, 18, 11, INK, 2);
  box(x - 4, head + 5, 11, 1, "#586275");
  round(x - 14, head + 7, 6, 8, INK);
  box(x - 13, head + 8, 4, 5, shade);
  box(x - 13, head + 8, 2, 4, cap);
  // Different expressions stay readable even with animations off.
  for (const q of [x, x + 7]) {
    const eye = head + 8;
    if (state === "failed") {
      p.dotLine(q - 1, eye, [[0, 0], [2, 0], [1, 1], [0, 2], [2, 2]], signal);
    } else if (state === "done") {
      box(q - 1, eye + 1, 4, 1, signal);
      box(q, eye, 2, 1, signal);
    } else if (state === "idle" || time % 37 === 23) {
      box(q - 1, eye + 2, 4, 1, signal);
    } else {
      box(q, eye, 2, state === "waiting" ? 5 : 4, signal);
      box(q, eye, 1, 1, PAPER);
    }
  }
  for (let j = 0; j < 2; j++) {
    const a = x + j * 7 - 2;
    const b = y - 12 - (typing === 1 + j * 2 ? 2 : 0);
    round(a, b, 11, 6, INK);
    box(a + 1, b + 1, 9, 4, shell);
    box(a + 2, b + 1, 5, 1, cap);
  }
}

function badge(p, x, y, state, time) {
  const { box, round, dotLine } = p;
  const [color, dark] = STATUS[state];
  round(x - 9, y - 7, 19, 15, INK, 2);
  box(x - 2, y + 8, 5, 2, INK);
  box(x, y + 10, 1, 1, INK);
  round(x - 8, y - 6, 17, 13, color, 2);
  box(x - 1, y + 7, 3, 1, color);
  if (state === "active") {
    for (let i = 0; i < 3; i++) {
      const height = 3 + (time + i * 2) % 6;
      box(x + i * 4 - 5, y + 4 - height, 2, height, dark);
    }
  } else if (state === "queued") {
    // Clock hands distinguish this desk from the idle ellipsis.
    box(x - 1, y - 4, 2, 5, dark);
    box(x - 1, y, 6, 2, dark);
  } else if (state === "paused") {
    for (const a of [-3, 1]) box(x + a, y - 4, 3, 8, dark);
  } else if (state === "waiting") {
    // A question for the operator. Reserve the exclamation mark for failures.
    box(x - 3, y - 5, 6, 2, dark);
    box(x - 4, y - 4, 2, 2, dark);
    box(x + 2, y - 4, 2, 4, dark);
    box(x, y - 1, 3, 2, dark);
    box(x - 1, y, 2, 2, dark);
    box(x - 1, y + 3, 3, 2, dark);
  } else if (state === "idle") {
    for (const a of [-5, -1, 3]) box(x + a, y - 1, 2, 2, dark);
  } else if (state === "done") {
    for (let i = 0; i < 3; i++) {
      dotLine(x - 5 + i, y, [[0, 0], [1, 1], [2, 2], [3, 3], [4, 2], [5, 1], [6, 0], [7, -1], [8, -2], [9, -3]], dark);
    }
  } else {
    box(x - 1, y - 5, 3, 6, dark);
    box(x - 1, y + 3, 3, 2, dark);
  }
}

function station(p, desk, row, active, hovered, time) {
  const { box, round, shadow, top } = p;
  const { x, y, index } = desk;
  const state = Object.hasOwn(STATUS, row?.state) ? row.state : "idle";
  const [signal] = STATUS[state];
  if (active || hovered) {
    top(x - 36, y - 13, 78, 24, active ? TEAL : "#8e674e");
    top(x - 35, y - 11, 74, 20, active ? "#8ae3cc" : "#ffda8d");
    top(x - 33, y - 9, 70, 16, active ? "#6ab6aa" : "#ecb576");
  }
  // Standing desk, keyboard, screen and a cup.
  shadow(x - 22, y - 1, 53);
  for (const a of [x - 10, x + 31]) {
    box(a, y - 12, 5, 15, "#613d42");
    box(a + 1, y - 9, 2, 10, "#ac6243");
  }
  box(x - 13, y - 12, 52, 5, "#75403a");
  box(x - 12, y - 12, 50, 3, COPPER);
  top(x - 7, y - 24, 52, 12, "#925139");
  top(x - 6, y - 23, 50, 11, "#ffda99");
  box(x - 12, y - 13, 51, 2, "#f5b871");
  top(x - 3, y - 17, 16, 4, INK);
  for (let j = 0; j < 6; j++) box(x - 3 + j * 2, y - 16, 1, 2, "#b0bfc4");
  round(x + 12, y - 20, 15, 3, "#484556");
  box(x + 17, y - 24, 5, 6, INK);
  round(x + 5, y - 39, 28, 19, INK, 2);
  box(x + 7, y - 38, 24, 1, "#768095");
  box(x + 7, y - 36, 24, 13, row ? "#1f3946" : "#465462");
  if (row) {
    const code = [9, 5, 13, 7];
    for (let i = 0; i < code.length; i++) {
      box(x + 9, y - 34 + i * 3, 1, 1, "#869eaa");
      const len = code[i];
      const width = state === "active" && i === 3 ? 1 + time % 12 : len;
      box(x + 12 + i % 2 * 2, y - 34 + i * 3, width, 1, i === 1 ? "#ffcc7b" : signal);
    }
    box(x + 27, y - 22, 3, 1, signal);
  } else {
    box(x + 9, y - 35, 18, 1, "#546370");
  }
  if (index % 2 === 0) {
    round(x + 35, y - 23, 7, 6, COPPER);
    box(x + 34, y - 24, 6, 7, PAPER);
    box(x + 35, y - 23, 4, 1, "#8d5b44");
    box(x + 34, y - 18, 6, 1, "#dfb585");
    if (row && state === "active") {
      const steam = Math.floor(time / 2) % 4;
      for (let j = 0; j < 3; j++) {
        const curl = (steam + j) % 3;
        box(x + 35 + curl, y - 27 - 2 * j, 2, 2, "#fffce9ae");
      }
    }
  } else plant(p, x + 37, y - 17);
  if (!row) return;
  worker(p, x - 16, y, SHELLS[index], state, time);
  if (row.advisor) advisor(p, x - 33, y - 38);
  badge(p, x + 18, y - 53 + (state === "waiting" && time % 14 < 3 ? -1 : 0), state, time);
  // The number maps to the row in the adjacent list.
  const digits = String(desk.number);
  const plateWidth = digits.length * 4 + 5;
  const sx = x + 21 - Math.floor(plateWidth / 2);
  round(sx, y - 13, plateWidth, 9, active ? TEAL : INK);
  for (let k = 0; k < digits.length; k++) {
    for (let j = 0; j < 5; j++) {
      const mask = Number(NUMERALS[digits[k]][j]);
      for (let i = 0; i < 3; i++) {
        if (mask & (4 >> i)) box(sx + k * 4 + i + 3, y - 11 + j, 1, 1, PAPER);
      }
    }
  }
  if (active || hovered) {
    const color = hovered ? INK : TEAL;
    for (const a of [-37, 43]) {
      box(x + a, y - 51, 2, 8, color);
      box(x + a - (a > 0 ? 6 : 0), y - 51, 8, 2, color);
      box(x + a, y + 2, 2, 8, color);
      box(x + a - (a > 0 ? 6 : 0), y + 8, 8, 2, color);
    }
  }
}

function conveyor(p, width, height, time) {
  for (let x = (time * 2) % 79 - 20; x < width; x += 79) {
    const y = height - 15;
    p.round(x, y, 17, 11, "#663f3c");
    p.box(x + 1, y + 1, 15, 9, "#d98948");
    p.box(x + 1, y + 1, 15, 3, "#ffcf80");
    p.box(x + 7, y + 1, 3, 6, "#fff3c3");
    p.box(x + 2, y + 6, 4, 3, PAPER);
  }
}

// Couriers are driven by a specific exchange, never inferred from two busy desks.
const MAIL = {
  message: ["#a6e2fc", "#24456a"],
  question: ["#ffe38b", "#784228"],
  answer: ["#9bf2df", "#175957"],
  advice: ["#d9d3ff", "#4d4382"],
  decision: ["#a6eac0", "#24563e"],
};

function advisor(p, x, y) {
  // A small gilt star pinned to the side of the headset.
  const shape = ["....#....", "...#*#...", "...#*#...", "###***###", "#*******#",
    ".#*****#.", "..#***#..", ".#**#**#.", ".#*#.#*#.", ".##...##."];
  shape.forEach((line, j) => {
    for (let i = 0; i < line.length; i++) {
      if (line[i] !== ".") p.box(x + i, y + j, 1, 1, line[i] === "#" ? INK : "#ffd964");
    }
  });
  p.box(x + 3, y + 3, 2, 1, PAPER);
}

// Bend the path into the aisle to keep it clear of the monitors and desk numbers.
// Sample by distance so the dots stay evenly spaced as the route turns.
function flightPath(a, b) {
  const x = a.x - 15, y = a.y - 53, u = b.x - 15, v = b.y - 53;
  const path = [[x, y]];
  function curve(cx, cy, endX, endY) {
    const [startX, startY] = path.at(-1);
    const length = Math.ceil(Math.hypot(cx - startX, cy - startY) + Math.hypot(endX - cx, endY - cy));
    for (let i = 1; i <= length; i++) {
      const t = i / length, r = 1 - t;
      const px = r * r * startX + 2 * t * r * cx + t * t * endX;
      const py = r * r * startY + 2 * t * r * cy + t * t * endY;
      const [lastX, lastY] = path.at(-1);
      if (Math.hypot(px - lastX, py - lastY) >= 1.5) path.push([px, py]);
    }
  }
  if (y === v) {
    // Lift above the nearest status badge even when crossing two desks.
    const offset = 30 * Math.sign(u - x);
    curve(x + offset / 3, y - 15, x + offset, y - 15);
    curve((x + u) / 2, y - 19, u - offset, v - 15);
    curve(u - offset / 3, v - 15, u, v);
  } else {
    const aisle = Math.max(x, u) - 35;
    const direction = Math.sign(v - y);
    const bend = 16 * direction;
    if (x < aisle) {
      curve(x + 10, y - 15, x + 30, y - 15);
      curve(aisle - 28, y - 16, aisle - 18, y - 12);
      curve(aisle, y - 12, aisle, y + bend);
    } else curve(aisle, y - 9, aisle, y + bend);
    curve(aisle, (y + v) / 2, aisle, v - bend);
    if (u < aisle) {
      curve(aisle, v - 12, aisle - 18, v - 12);
      curve(aisle - 28, v - 16, u + 30, v - 15);
      curve(u + 10, v - 15, u, v);
    } else curve(aisle, v - 9, u, v);
  }
  return path.map(([px, py]) => [Math.round(px), Math.round(py)]);
}

function deliver(p, route, frame) {
  const { box, round } = p;
  const { path, kind } = route;
  const [paper, ink] = MAIL[kind];
  const [x, y] = path[0], [u, v] = path.at(-1);
  const position = Math.floor(path.length * (0.12 + 0.73 * (frame / 18)));
  for (let j = 1; j < path.length; j += 3) {
    const [a, b] = path[j];
    round(a - 1, b - 1, 3, 3, ink);
    if (j < position) box(a, b, 1, 1, PAPER);
  }
  round(x - 4, y - 4, 9, 9, ink, 2);
  round(x - 2, y - 2, 5, 5, paper);
  // Accent at the destination is visible with reduced motion, too.
  round(u - 8, v - 7, 17, 15, INK, 2);
  round(u - 7, v - 6, 15, 13, paper, 2);
  box(u - 2, v + 8, 5, 2, INK);
  box(u - 1, v + 7, 3, 1, paper);
  if (kind === "question") {
    box(u - 2, v - 4, 5, 2, ink);
    box(u - 3, v - 3, 2, 2, ink);
    box(u + 2, v - 3, 2, 3, ink);
    box(u, v - 1, 3, 2, ink);
    box(u, v, 2, 2, ink);
    box(u, v + 3, 2, 2, ink);
  } else if (kind === "message") {
    for (const dx of [-4, 0, 4]) box(u + dx - 1, v - 1, 2, 2, ink);
  } else if (kind === "decision") {
    for (let i = 0; i < 3; i++) {
      p.dotLine(u - 5 + i, v, [[0, 0], [1, 1], [2, 2], [3, 3], [4, 2], [5, 1], [6, 0], [7, -1], [8, -2], [9, -3]], ink);
    }
  } else if (kind === "advice") {
    round(u - 4, v - 5, 9, 7, ink, 2);
    round(u - 2, v - 4, 5, 5, "#ffda73");
    box(u - 1, v - 3, 2, 2, PAPER);
    box(u - 2, v + 1, 5, 2, ink);
    box(u - 1, v + 4, 3, 1, ink);
  } else {
    box(u - 1, v - 4, 3, 6, ink);
    box(u - 1, v + 3, 3, 2, ink);
  }
  // Keep the envelope above the trail without hiding either endpoint.
  const [mx, my] = path[position];
  return () => courier(p, mx, my, paper, ink);
}

function courier({ box, round }, mx, my, paper, ink) {
  round(mx - 7, my - 5, 15, 11, INK);
  box(mx - 6, my - 4, 13, 9, paper);
  for (let j = 0; j < 5; j++) {
    box(mx - 6 + j, my - 4 + j, 3, 1, ink);
    box(mx + 4 - j, my - 4 + j, 3, 1, ink);
  }
  box(mx - 1, my + 1, 3, 2, ink);
}

let sequence = 0;

// Render at most six stations. A selection farther down the list occupies the
// last desk, with its original number. No simulated workers in an empty room.
export function createFactoryFloor(container, { onSelect }) {
  const canvas = document.createElement("canvas");
  // Hardened browsers can disable the drawing context. The adjacent list
  // remains the authoritative way to open any session in that case.
  if (!canvas.getContext?.("2d")) {
    const fallback = document.createElement("p");
    fallback.textContent = "Canvas is unavailable. Select a session from the list.";
    container.replaceChildren(fallback);
    return { update() {}, destroy: () => fallback.remove() };
  }
  const backdrop = document.createElement("canvas");
  const labels = document.createElement("div");
  const prefix = "factory-floor-" + ++sequence + "-";
  labels.className = "sr-only";
  canvas.setAttribute("role", "listbox");
  canvas.setAttribute("aria-label", "Factory desks. Use the arrow keys to explore and Enter to select.");
  container.replaceChildren(canvas, labels);

  let compact, p, desks, timer;
  let rows = [];
  let selected = null;
  let cursor = null;
  let hover = null;
  let time = 0;
  let belt = 0;
  let delivery = null, frame = 0;
  let destroyed = false;
  let visible = true;
  const motion = window.matchMedia("(prefers-reduced-motion: reduce)");

  function layout() {
    if (destroyed) return;
    const narrow = container.clientWidth < 550;
    if (compact === narrow) return;
    compact = narrow;
    const w = compact ? 236 : 400;
    const h = compact ? 275 : 204;
    canvas.width = backdrop.width = w;
    canvas.height = backdrop.height = h;
    p = brush(canvas);
    const cols = compact ? 2 : 3;
    desks = Array.from({ length: 6 }, (_, index) => ({
      index,
      x: (compact ? 59 : 78) + index % cols * (compact ? 118 : 122),
      y: 103 + Math.floor(index / cols) * 72,
    }));
    room(brush(backdrop), w, h, compact, desks);
    if (delivery) delivery.path = flightPath(desks[delivery.from], desks[delivery.to]);
    paint();
  }

  function paint() {
    p.ctx.drawImage(backdrop, 0, 0);
    const envelope = delivery && deliver(p, delivery, motion.matches ? 10 : frame);
    for (const desk of desks) {
      const row = rows[desk.index];
      desk.number = row?.number;
      const highlighted = !!row && (row.id === hover || row.id === cursor);
      const moving = row?.state === "active" || row?.state === "waiting";
      station(p, desk, row, !!row && row.id === selected, highlighted, (moving ? time : 0) + desk.index * 5);
    }
    envelope?.();
    conveyor(p, canvas.width, canvas.height, belt);
  }

  function animate() {
    const busy = (delivery && frame < 18) || rows.some(row => row.state === "active" || row.state === "waiting");
    if (destroyed || !visible || document.hidden || !busy || motion.matches) {
      clearInterval(timer);
      timer = null;
    } else if (timer == null) {
      timer = setInterval(() => {
        time++;
        if (delivery && frame < 18 && ++frame === 18) animate();
        if (rows.some(row => row.state === "active")) belt++;
        paint();
      }, 170);
    }
  }

  function pointer(event) {
    const rect = canvas.getBoundingClientRect();
    const x = (event.clientX - rect.left) * canvas.width / rect.width;
    const y = (event.clientY - rect.top) * canvas.height / rect.height;
    const desk = desks.find(d => x >= d.x - 42 && x < d.x + 47 && y >= d.y - 61 && y < d.y + 11);
    return desk && rows[desk.index];
  }

  function label(row) {
    const incoming = delivery?.receiver === row.id ? delivery.kind + " from desk " + rows[delivery.from].number : "";
    const outgoing = delivery?.sender === row.id ? delivery.kind + " to desk " + rows[delivery.to].number : "";
    return [row.number + ". " + row.label, row.harness, row.advisor && "Advisor", row.state,
      row.stage, incoming, outgoing].filter(Boolean).join(" · ");
  }

  function pointTo(row) {
    const id = row?.id ?? null;
    if (id === hover) return;
    hover = id;
    canvas.classList.toggle("factory-floor-hot", !!row);
    canvas.title = row ? label(row) : "";
    paint();
  }

  function move(row) {
    cursor = row?.id ?? null;
    if (row) canvas.setAttribute("aria-activedescendant", prefix + row.number);
    else canvas.removeAttribute("aria-activedescendant");
    paint();
  }

  canvas.addEventListener("pointermove", e => pointTo(pointer(e)));
  canvas.addEventListener("pointerleave", () => pointTo(null));
  canvas.addEventListener("click", e => {
    const row = pointer(e);
    if (!row) return;
    move(row);
    onSelect(row.id);
  });
  const start = () => rows.find(row => row.id === selected) || rows[0];
  canvas.addEventListener("focus", () => move(start()));
  canvas.addEventListener("blur", () => move(null));
  canvas.addEventListener("keydown", event => {
    if (!rows.length || event.altKey || event.ctrlKey || event.metaKey) return;
    const cols = compact ? 2 : 3;
    const i = Math.max(0, rows.findIndex(row => row.id === cursor));
    let next;
    switch (event.key) {
      case "ArrowRight": next = i + 1; break;
      case "ArrowLeft": next = i - 1; break;
      case "ArrowUp": next = i - cols; break;
      case "ArrowDown": next = i + cols; break;
      case "Home": next = 0; break;
      case "End": next = rows.length - 1; break;
      case " ":
      case "Enter":
        event.preventDefault();
        if (!event.repeat) onSelect(rows[i].id);
        return;
      default: return;
    }
    event.preventDefault();
    move(rows[Math.max(0, Math.min(next, rows.length - 1))]);
  });

  function update(items, selectedId, exchange = null) {
    if (destroyed) return;
    selected = selectedId;
    rows = items.slice(0, 6).map((row, i) => ({ ...row, number: i + 1 }));
    const i = items.findIndex(row => row.id === selected);
    if (i >= 6) rows[5] = { ...items[i], number: i + 1 };
    const from = rows.findIndex(row => row.id === exchange?.from);
    const to = rows.findIndex(row => row.id === exchange?.to);
    if (from >= 0 && to >= 0 && from !== to && Object.hasOwn(MAIL, exchange?.kind)) {
      if (delivery?.sender !== exchange.from || delivery?.receiver !== exchange.to || delivery?.kind !== exchange.kind) {
        frame = 0;
      }
      delivery = { from, to, sender: exchange.from, receiver: exchange.to, kind: exchange.kind,
        path: flightPath(desks[from], desks[to]) };
    } else delivery = null;
    const options = rows.map(row => {
      const option = document.createElement("span");
      option.id = prefix + row.number;
      option.setAttribute("role", "option");
      option.setAttribute("aria-selected", String(row.id === selected));
      option.textContent = label(row);
      return option;
    });
    labels.replaceChildren(...options);
    canvas.tabIndex = rows.length ? 0 : -1;
    canvas.setAttribute("aria-owns", options.map(o => o.id).join(" "));
    if (hover != null) {
      const current = rows.find(row => row.id === hover);
      if (current) canvas.title = label(current);
      else pointTo(null);
    }
    if (document.activeElement === canvas) move(rows.find(row => row.id === cursor) || start());
    else paint();
    animate();
  }

  function changedMotion() {
    animate();
    paint();
  }

  const size = typeof ResizeObserver === "function" ? new ResizeObserver(layout) : null;
  const viewport = typeof IntersectionObserver === "function" ? new IntersectionObserver(([entry]) => {
    visible = entry.isIntersecting;
    animate();
  }) : null;
  if (size) size.observe(container);
  else window.addEventListener("resize", layout);
  viewport?.observe(canvas);
  motion.addEventListener("change", changedMotion);
  document.addEventListener("visibilitychange", animate);
  layout();
  update([], null);
  return {
    update,
    destroy() {
      destroyed = true;
      clearInterval(timer);
      motion.removeEventListener("change", changedMotion);
      document.removeEventListener("visibilitychange", animate);
      size?.disconnect();
      if (!size) window.removeEventListener("resize", layout);
      viewport?.disconnect();
      canvas.remove();
      labels.remove();
    },
  };
}
