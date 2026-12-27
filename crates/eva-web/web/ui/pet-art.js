// Eva's original companions, drawn as one shared puppet. Every character has the
// same named parts, so a pose in pet.css works for all of them.
import { svgNode as svg } from "./studio.js";

const INK = "#241f38", CREAM = "#fff6e6", BLUSH = "#ff8f8a", GOLD = "#ffc857";

const channels = hex => [1, 3, 5].map(i => parseInt(hex.slice(i, i + 2), 16));
function mix(a, b, share) {
  const to = channels(b);
  return "#" + channels(a).map((v, i) => Math.round(v + (to[i] - v) * share).toString(16).padStart(2, "0")).join("");
}
function tones(coat) {
  const [r, g, b] = channels(coat);
  return {
    coat, shade: mix(coat, INK, .11), deep: mix(coat, INK, .56), soft: mix(coat, CREAM, .4), pale: mix(coat, CREAM, .84),
    // A very dark coat needs a light rim, or the eyes would disappear into it.
    rim: r * .3 + g * .59 + b * .11 < 82 ? CREAM : "none",
  };
}

const path = (d, fill, more) => svg("path", { d, fill, ...more });
const line = (d, stroke, width, more) =>
  path(d, "none", { stroke, "stroke-width": width, "stroke-linecap": "round", "stroke-linejoin": "round", ...more });
const oval = (cx, cy, rx, ry, fill, more) => svg("ellipse", { cx, cy, rx, ry, fill, ...more });
const part = (name, ...nodes) => svg("g", { class: name.split(" ").map(n => "pt-" + n).join(" ") }, ...nodes);
const flip = (...nodes) => svg("g", { transform: "matrix(-1 0 0 1 120 0)" }, ...nodes);

// A leg that sits in front of the body at rest and is long enough to wave when raised.
const paw = (t, x, tip) => [
  line(`M${x} 88V107`, t.coat, 13),
  oval(x, 109, 7.4, 5.4, tip),
  line(`M${x - 2.4} 109.5v3M${x + 2.4} 109.5v3`, t.shade, 1.4),
];

const characters = {
  cat: {
    name: "Pip", color: "#b499fb", eyes: [42, 78, 53], mouth: 61, paws: true,
    tail: t => [line("M80 107C101 110 109 95 101 84C96 77 102 69 109 73", t.coat, 10), line("M101.5 77C102 70 106 70 109 73", t.pale, 10)],
    body: t => [
      path("M43 74C33 86 30 101 34 110Q36 114 42 114H78Q84 114 86 110C90 101 87 86 77 74Z", t.coat),
      path("M77 74C87 86 90 101 86 110Q84 114 78 114H70C80 103 81 88 73 74Z", t.shade),
      oval(60, 95, 13, 15, t.pale),
    ],
    arm: (t, x) => paw(t, x, t.pale),
    ear: t => [
      path("M29 45L25 17Q25 10 31 13L55 28Z", t.coat, { stroke: t.coat, "stroke-width": 3, "stroke-linejoin": "round" }),
      path("M33 36L31 21L45 30Z", BLUSH, { opacity: .75, stroke: BLUSH, "stroke-width": 2, "stroke-linejoin": "round" }),
    ],
    head: t => [
      path("M24 54C24 33 39 23 60 23S96 33 96 54S80 80 60 80S24 73 24 54Z", t.coat),
      path("M96 54C96 73 80 80 60 80C46 80 34 77 28 68C42 75 86 76 92 42Q96 47 96 54Z", t.shade),
      path("M67 41C70 31 84 27 91 35C97 42 97 57 90 63C83 68 72 66 68 58Q64.5 50 67 41Z", t.deep, { opacity: .26 }),
      line("M60 25.5V34M51 27L52.5 33.5", t.deep, 3.6, { opacity: .4 }),
    ],
    face: t => [
      oval(60, 65, 15, 9.5, t.pale),
      path("M56 57.5H64Q65 57.5 64.5 59L61.5 61.8Q60 63 58.5 61.8L55.5 59Q55 57.5 56 57.5Z", INK),
      line("M20 58L29 60M20 66.5L29 65M100 58L91 60M100 66.5L91 65", t.deep, 1.5, { opacity: .5 }),
    ],
  },

  fox: {
    name: "Ember", color: "#f49956", eyes: [43, 77, 51], mouth: 73, paws: true,
    tail: t => [
      path("M76 112C97 118 117 104 116 82C115.5 69 108 60 98 56C100 67 92 73 85 81C77 90 73 101 76 112Z", t.coat),
      path("M116 82C115.5 69 108 60 98 56C100 65 95.5 70.5 90 76C96 74.5 100 79 103 77C105 83 110 79 116 82Z", t.pale),
    ],
    body: t => [
      path("M44 76C35 87 33 101 37 110Q39 114 45 114H75Q81 114 83 110C87 101 85 87 76 76Z", t.coat),
      path("M46 77Q60 84 74 77C76 90 69 99 65 102Q60 106 55 102C51 99 44 90 46 77Z", t.pale),
    ],
    arm: (t, x) => [line(`M${x} 88V96`, t.coat, 12.5), line(`M${x} 98V108.5`, t.deep, 12.5)],
    ear: t => [
      path("M27 46L22 9Q22 2 28 6L56 30Z", t.coat, { stroke: t.coat, "stroke-width": 3, "stroke-linejoin": "round" }),
      path("M23.5 20L22 9Q22 2 28 6L37 13.5Q29 15 23.5 20Z", t.deep, { stroke: t.deep, "stroke-width": 3, "stroke-linejoin": "round" }),
      path("M32 38L30 23L45 32Z", t.pale, { stroke: t.pale, "stroke-width": 2, "stroke-linejoin": "round" }),
    ],
    head: t => [
      path("M60 84C51 84 45 76 34 73C24 70 19 63 21 53C24 35 40 25 60 25S96 35 99 53C101 63 96 70 86 73C75 76 69 84 60 84Z", t.coat),
      path("M20.7 57C31 51 47 56 53 66Q57 71 60 71T67 66C73 56 89 51 99.3 57C99 65 94 70.5 86 73C75 76 69 84 60 84S45 76 34 73C26 70.5 21 65 20.7 57Z", t.pale),
    ],
    tuft: t => path("M50 27Q52 17 62 14Q59 19 61 21Q66 17 72 18Q66 21 67 27Q60 24 50 27Z", t.coat),
    face: () => [oval(60, 68.5, 5.4, 4, INK), oval(58.5, 67.2, 1.5, 1, "#fff", { opacity: .6 })],
  },

  owl: {
    name: "Pebble", color: "#8faaff", eyes: [42, 78, 51], mouth: 0,
    tail: t => [path("M50 106L46 117H74L70 106Z", t.deep)],
    body: t => [
      path("M60 46C86 46 97 64 97 84C97 104 82 114 60 114S23 104 23 84C23 64 34 46 60 46Z", t.coat),
      path("M60 66C76 66 83 78 83 90C83 103 73 109 60 109S37 103 37 90C37 78 44 66 60 66Z", t.pale),
      line("M46 87q4 4.5 8 0M56 87q4 4.5 8 0M66 87q4 4.5 8 0M51 95.5q4 4.5 8 0M61 95.5q4 4.5 8 0", t.coat, 2.6),
      line("M47 113.5v2M52 113.5v2M68 113.5v2M73 113.5v2", GOLD, 4),
    ],
    arm: t => [
      path("M31 70C20 78 16 94 23 107Q26 110 29 106C37 97 40 84 38 74Q35 67 31 70Z", t.shade),
      line("M24 93Q27 97 31 94M22.5 101Q25 103.5 28 101.5", t.coat, 2),
    ],
    ear: t => [path("M24 40C18 28 18 15 23 8C31 13 42 17 52 24Z", t.coat), path("M24.5 24C22 18 22 13 23.5 10.5C29 14.5 35 17 40 20Z", t.deep, { opacity: .7 })],
    head: t => [
      path("M60 20C84 20 98 33 98 52S82 80 60 80S22 71 22 52S36 20 60 20Z", t.coat),
      path("M54 22L60 41L66 22Q60 20.5 54 22Z", t.deep, { opacity: .5 }),
      oval(42, 52, 17.5, 18, t.pale), oval(78, 52, 17.5, 18, t.pale),
    ],
    face: () => [path("M60 53.5Q65.5 55.5 65 60Q64 65.5 60 68Q56 65.5 55 60Q54.5 55.5 60 53.5Z", GOLD), line("M56 60.5Q60 63 64 60.5", "#c98a1b", 1.5)],
    iris: GOLD,
  },

  bot: {
    name: "Bit", color: "#62cfb9", eyes: [44, 76, 50], mouth: 60,
    tail: () => [],
    body: t => [
      line("M51 104V111M69 104V111", t.deep, 9),
      path("M46 76H74Q83 76 83 86V97Q83 107 73 107H47Q37 107 37 97V86Q37 76 46 76Z", t.coat),
      path("M74 76Q83 76 83 86V97Q83 107 73 107H66Q76 100 74 76Z", t.shade),
      path("M52 86H68Q72 86 72 90V96Q72 100 68 100H52Q48 100 48 96V90Q48 86 52 86Z", t.pale),
      path("M60 97L55.3 92.4Q53.7 89 57 88.6Q59 88.5 60 90.4Q61 88.5 63 88.6Q66.3 89 64.7 92.4Z", BLUSH),
    ],
    arm: (t, x) => [line(`M${x < 60 ? 35 : 85} 85V98`, t.deep, 6), oval(x < 60 ? 35 : 85, 102, 6.5, 6.5, t.coat)],
    ear: () => [],
    head: t => [
      part("antenna", line("M60 26V13", t.deep, 4), oval(60, 10, 6, 6, BLUSH), oval(58, 8, 1.8, 1.5, "#fff", { opacity: .7 })),
      line("M20 45V58M100 45V58", t.deep, 7),
      path("M41 24H79Q98 24 98 43V59Q98 78 79 78H41Q22 78 22 59V43Q22 24 41 24Z", t.coat),
      path("M79 24Q98 24 98 43V59Q98 78 79 78H60Q91 76 88 30Q84 24 79 24Z", t.shade),
      path("M43 33H77Q90 33 90 46V57Q90 70 77 70H43Q30 70 30 57V46Q30 33 43 33Z", INK),
      line("M38 42Q39 39 43 39", "#fff", 2.4, { opacity: .22 }),
    ],
    face: () => [],
    glow: "#a8f7ff",
  },

  sprout: {
    name: "Sprig", color: "#8ccf6b", eyes: [44, 76, 68], mouth: 75,
    tail: () => [],
    body: t => [
      line("M48 110V113M72 110V113", t.deep, 9),
      path("M60 36C86 36 101 58 101 81C101 102 84 112 60 112S19 102 19 81C19 58 34 36 60 36Z", t.pale),
      path("M101 81C101 102 84 112 60 112C44 112 30 108 24 97C44 107 88 104 93 58Q101 69 101 81Z", t.soft),
    ],
    arm: t => [path("M22 80C13 82 11 92 16 97Q20 100 24 96Q29 90 28 83Q26 79 22 80Z", t.soft)],
    ear: t => [
      path("M60 33C51 33 31 31 26 13Q25 9 29 9C49 6 60 18 60 33Z", t.coat),
      line("M58 31Q50 19 38 15", t.deep, 1.8, { opacity: .45 }),
    ],
    head: t => [line("M60 40V31", t.deep, 4.5), oval(35, 52, 2, 1.4, t.coat, { opacity: .6 }), oval(41, 47, 1.6, 1.2, t.coat, { opacity: .6 })],
    face: () => [],
  },
};

const known = kind => characters[kind] || characters.cat;
export const companions = Object.entries(characters).map(([kind, c]) => [kind, c.name, c.color]);

function openEye(x, y, iris, glow, t) {
  if (glow) return part("lid", svg("rect", { x: x - 5, y: y - 7.5, width: 10, height: 15, rx: 5, fill: glow }));
  return part("lid", iris ? oval(x, y, 11, 11.5, iris) : "",
    oval(x, y, iris ? 8 : 6, iris ? 9 : 7.6, INK, { stroke: t.rim, "stroke-width": 1.8 }),
    oval(x + 2.2, y - 2.8, 2.3, 2.6, "#fff"), oval(x - 2, y + 3.4, 1.2, 1.3, "#fff", { opacity: .75 }));
}
function eyes({ eyes: [left, right, y], iris, glow }, t) {
  const tone = glow || INK;
  const each = (name, draw) => part("eye " + name, draw(left), draw(right));
  const open = x => openEye(x, y, iris, glow, t);
  const stroke = t.rim === "none" || glow ? tone : t.rim;
  return part("eyes",
    each("open", open),
    each("happy", x => line(`M${x - 7} ${y + 2.5}Q${x} ${y - 8} ${x + 7} ${y + 2.5}`, stroke, 3.6)),
    each("shut", x => line(`M${x - 7} ${y}Q${x} ${y + 6.5} ${x + 7} ${y}`, stroke, 3.2)),
    each("wink", x => x === left ? open(x) : line(`M${x - 7} ${y + 2.5}Q${x} ${y - 8} ${x + 7} ${y + 2.5}`, stroke, 3.6)),
    part("brows", line(`M${left - 7} ${y - 12}L${left + 5} ${y - 16}M${right + 7} ${y - 12}L${right - 5} ${y - 16}`, stroke, 3)));
}

const smile = (y, tone) => line(`M54 ${y + 1.5}Q57 ${y + 5} 60 ${y + 1.5}Q63 ${y + 5} 66 ${y + 1.5}`, tone, 2.2);
function mouths({ mouth: y, glow }, t) {
  if (!y) return null;
  const tone = glow || (t.rim === "none" ? INK : t.rim);
  const tongue = glow ? null : path(`M57 ${y + 7}Q60 ${y + 4} 63 ${y + 7}Q60 ${y + 9.5} 57 ${y + 7}Z`, BLUSH);
  return part("mouths",
    glow ? "" : part("mouth blep", path(`M58.5 ${y + 2.5}Q58 ${y + 9} 61.5 ${y + 9}T64.5 ${y + 3.5}Q62 ${y + 5} 58.5 ${y + 2.5}Z`, BLUSH)),
    part("mouth rest", smile(y, tone)),
    part("mouth smile", path(`M53 ${y + 1}Q60 ${y + 2.5} 67 ${y + 1}Q66.5 ${y + 10} 60 ${y + 10}T53 ${y + 1}Z`, tone), tongue),
    part("mouth oh", oval(60, y + 4.5, 3.4, 4.2, tone)),
    part("mouth sad", line(`M54.5 ${y + 5.5}Q60 ${y + .5} 65.5 ${y + 5.5}`, tone, 2.4)));
}

const HEART = "l-4.6 -4.5q-2.4 -3.8 1.5 -4.6q2.2 -.2 3.1 1.9q.9 -2.1 3.1 -1.9q3.9 .8 1.5 4.6z";
const keyboard = () => part("prop keys",
  path("M31 106H89Q92 106 92.5 109L93.5 115Q94 118 91 118H29Q26 118 26.5 115L27.5 109Q28 106 31 106Z", "#4a4568"),
  line("M34 110H38M43 110H47M52 110H56M61 110H65M70 110H74M79 110H83M40 114H78", "#d9d3f0", 2));
function props(t) {
  return [
    part("prop dots", oval(97, 27, 3, 3, t.soft), oval(105, 17, 4.4, 4.4, t.soft), oval(113, 5, 5.8, 5.8, t.soft)),
    part("prop zed", line("M101 34h7l-7 8h7", t.coat, 2.8), line("M110 16h9l-9 10h9", t.coat, 3.2)),
    part("prop drop", path("M106 22Q111.5 30 111.5 33.5A5.5 5.5 0 0 1 100.5 33.5Q100.5 30 106 22Z", "#7cc4ff")),
    part("prop hearts", path("M108 36" + HEART, BLUSH), path("M11 30" + HEART, BLUSH), path("M115 15" + HEART, BLUSH, { opacity: .55 })),
    part("prop party",
      line("M8 26L1 20M112 26L119 20M60 3V-5", GOLD, 3.4), line("M35 4L31 -4M85 4L89 -4", BLUSH, 3.4),
      oval(14, 7, 2.8, 2.8, t.coat), oval(106, 7, 2.8, 2.8, "#7cc4ff"), oval(73, -4, 2.3, 2.3, "#7cc4ff"), oval(47, -4, 2.3, 2.3, t.coat)),
  ];
}


// The full figure used by the companion, its previews and the choices in Settings.
export function figure(kind, color, pose = "idle") {
  const c = known(kind), t = tones(color);
  const arms = [part("arm left", ...c.arm(t, 48)),
    part("arm right", ...(c.arm.length > 1 ? c.arm(t, 72) : [flip(...c.arm(t))]))];
  return svg("svg", { viewBox: "0 0 120 120", class: "pet-sprite", "aria-hidden": "true", "data-kind": kind, "data-pose": pose },
    oval(60, 115, 33, 4, INK, { class: "pt-shadow" }),
    part("all",
      part("tail", ...c.tail(t)),
      part("trunk", ...c.body(t)), keyboard(),
      ...(c.paws ? [] : arms),
      part("head",
        part("ear left", ...c.ear(t)), part("ear right", flip(...c.ear(t))),
        c.tuft ? c.tuft(t) : "", ...c.head(t),
        part("face", ...c.face(t),
          oval(32, c.eyes[2] + 11, 5.5, 3.2, BLUSH, { class: "pt-cheek" }),
          oval(88, c.eyes[2] + 11, 5.5, 3.2, BLUSH, { class: "pt-cheek" }),
          mouths(c, t) || "", eyes(c, t))),
      ...(c.paws ? arms : [])),
    ...props(t));
}

// Only the head, for the round agent portraits.
export function portrait(kind, color) {
  const c = known(kind), t = tones(color), y = c.eyes[2];
  const tone = c.glow || (t.rim === "none" ? INK : t.rim);
  return svg("svg", { viewBox: kind === "sprout" ? "8 4 104 104" : "10 0 100 88" },
    kind === "sprout" ? svg("g", {}, ...c.body(t)) : "",
    ...c.ear(t), flip(...c.ear(t)), c.tuft ? c.tuft(t) : "", ...c.head(t), ...c.face(t),
    c.mouth ? smile(c.mouth, tone) : "", openEye(c.eyes[0], y, c.iris, c.glow, t), openEye(c.eyes[1], y, c.iris, c.glow, t));
}
