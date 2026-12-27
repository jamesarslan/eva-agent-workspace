// A line-by-line comparison for a reviewed change. All text stays plain text.
import { el } from "./dom.js";

const CONTEXT = 2;
const MAX_CELLS = 4_000_000;

// Rows are [mark, line]. The mark is "+" for added, "-" for removed or " ".
export function diffLines(before, after) {
  const a = before.replace(/\n$/, "").split("\n"), b = after.replace(/\n$/, "").split("\n");
  let start = 0, end = 0;
  while (start < Math.min(a.length, b.length) && a[start] === b[start]) start++;
  while (end < Math.min(a.length, b.length) - start && a[a.length - 1 - end] === b[b.length - 1 - end]) end++;
  const old = a.slice(start, a.length - end), next = b.slice(start, b.length - end);
  const same = (lines) => lines.map(line => [" ", line]);
  return [...same(a.slice(0, start)), ...changed(old, next), ...same(a.slice(a.length - end))];
}

function changed(old, next) {
  const width = next.length + 1;
  if ((old.length + 1) * width > MAX_CELLS) return [...old.map(l => ["-", l]), ...next.map(l => ["+", l])];
  // Longest common run of lines from each position to the end.
  const common = new Uint32Array((old.length + 1) * width);
  for (let i = old.length - 1; i >= 0; i--) for (let j = next.length - 1; j >= 0; j--) {
    common[i * width + j] = old[i] === next[j] ? common[(i + 1) * width + j + 1] + 1
      : Math.max(common[(i + 1) * width + j], common[i * width + j + 1]);
  }
  const rows = [];
  let i = 0, j = 0;
  while (i < old.length || j < next.length) {
    if (i < old.length && j < next.length && old[i] === next[j]) { rows.push([" ", old[i++]]); j++; }
    else if (j >= next.length || i < old.length && common[(i + 1) * width + j] >= common[i * width + j + 1]) rows.push(["-", old[i++]]);
    else rows.push(["+", next[j++]]);
  }
  return rows;
}

export function textDiff(before, after) {
  const rows = diffLines(before, after);
  const near = rows.map((_, i) => rows.slice(Math.max(0, i - CONTEXT), i + CONTEXT + 1).some(([mark]) => mark !== " "));
  const box = el("div", { class: "text-diff", tabIndex: 0, role: "group", attrs: { "aria-label": "Changes" } });
  for (let i = 0; i < rows.length; i++) {
    if (near[i]) {
      const [mark, line] = rows[i];
      const kind = mark === "+" ? "added" : mark === "-" ? "removed" : "";
      box.append(el("div", { class: "text-diff-line " + kind }, el("span", { text: mark, attrs: { "aria-label": kind || "unchanged" } }), el("code", { text: line || " " })));
      continue;
    }
    let hidden = 1;
    while (i + 1 < rows.length && !near[i + 1]) { hidden++; i++; }
    box.append(el("div", { class: "text-diff-gap", text: hidden + (hidden === 1 ? " unchanged line" : " unchanged lines") }));
  }
  return box;
}

// The changed files of a skill, each with its difference.
export function fileChanges(before, after) {
  const names = [...new Set([...Object.keys(before), ...Object.keys(after)])].filter(n => before[n] !== after[n]).sort();
  return el("div", { class: "studio-stack" },
    ...names.flatMap(n => [names.length > 1 || n !== "SKILL.md" ? el("strong", { text: n }) : "", textDiff(before[n] || "", after[n] || "")]));
}
