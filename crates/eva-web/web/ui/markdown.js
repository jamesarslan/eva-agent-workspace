// Safe Markdown formatter that builds DOM nodes directly and never parses HTML strings.
import { formulaAt, isFormulaLine, joinFormulas } from "./math.js";
import { tableChart } from "./table-chart.js";

const ARTIFACT_PATH_PREFIX = "/api/files/artifact?";

export function safeArtifactUrl(raw) {
  if (typeof raw !== "string") return "";
  const trimmed = raw.trim();
  if (!trimmed.startsWith(ARTIFACT_PATH_PREFIX)) return "";
  if (/[\0\r\n\s\\]/.test(trimmed)) return "";
  const qs = trimmed.slice(ARTIFACT_PATH_PREFIX.length);
  if (!qs) return "";
  try {
    const params = new URLSearchParams(qs);
    const p = (params.get("path") || "").trim();
    if (!p || p.includes("\0")) return "";
    return trimmed;
  } catch (_err) {
    return "";
  }
}

export function artifactFilenameFromUrl(artifactUrl) {
  const safe = safeArtifactUrl(artifactUrl);
  if (!safe) return "download";
  try {
    const params = new URLSearchParams(safe.slice(ARTIFACT_PATH_PREFIX.length));
    const p = (params.get("path") || "").trim();
    const parts = p.split(/[/\\]+/).filter(Boolean);
    return parts.length ? parts[parts.length - 1] : "download";
  } catch (_err) {
    return "download";
  }
}

function buildArtifactFigure(alt, artifactUrl) {
  const filename = artifactFilenameFromUrl(artifactUrl);
  const caption = String(alt || "").trim() || filename;

  const figure = document.createElement("figure");
  figure.className = "chat-artifact-figure";
  figure.setAttribute("data-artifact-state", "loading");

  const zoomBtn = document.createElement("button");
  zoomBtn.type = "button";
  zoomBtn.className = "chat-artifact-img-btn";
  zoomBtn.setAttribute("aria-label", "Zoom image: " + caption);
  zoomBtn.setAttribute("data-artifact-zoom", artifactUrl);
  zoomBtn.setAttribute("data-artifact-caption", caption);
  zoomBtn.setAttribute("data-artifact-filename", filename);

  const img = document.createElement("img");
  img.className = "chat-artifact-img";
  img.setAttribute("data-artifact-src", artifactUrl);
  img.setAttribute("alt", caption);

  const status = document.createElement("span");
  status.className = "chat-artifact-status";
  status.setAttribute("aria-live", "polite");
  status.textContent = "Loading image…";

  zoomBtn.append(img, status);

  const figcap = document.createElement("figcaption");
  figcap.className = "chat-artifact-caption";

  const capText = document.createElement("span");
  capText.className = "chat-artifact-caption-text";
  capText.textContent = caption;

  const dlBtn = document.createElement("button");
  dlBtn.type = "button";
  dlBtn.className = "btn sm quiet chat-artifact-dl-btn";
  dlBtn.setAttribute("data-artifact-download", artifactUrl);
  dlBtn.setAttribute("data-artifact-filename", filename);
  dlBtn.textContent = "Download";

  figcap.append(capText, dlBtn);
  figure.append(zoomBtn, figcap);
  return figure;
}

function matchStandaloneArtifactImage(trimmedLine) {
  const m = String(trimmedLine || "").match(/^!\[([^\]]*)\]\(([^)\s]+)\)$/);
  if (!m) return null;
  const url = safeArtifactUrl(m[2]);
  if (!url) return null;
  return { alt: m[1], url };
}

function safeLinkUrl(raw) {
  if (typeof raw !== "string") return "";
  const trimmed = raw.trim();
  if (!trimmed) return "";
  if (trimmed.startsWith("#/")) return trimmed;
  try {
    const parsed = new URL(trimmed);
    if (parsed.protocol === "https:" || parsed.protocol === "http:") {
      return parsed.href;
    }
  } catch (_err) {
    return "";
  }
  return "";
}

function isUnsafeScheme(raw) {
  const lower = String(raw || "").trim().toLowerCase();
  return (
    lower.startsWith("javascript:") ||
    lower.startsWith("data:") ||
    lower.startsWith("vbscript:")
  );
}

export function formatNonHttpTarget(raw) {
  const trimmed = String(raw || "").trim();
  if (!trimmed || isUnsafeScheme(trimmed)) return null;
  let fullPath = trimmed;
  if (fullPath.toLowerCase().startsWith("file://")) {
    fullPath = fullPath.slice(7);
    if (/^localhost\//i.test(fullPath)) {
      fullPath = fullPath.slice(9);
    }
    try {
      fullPath = decodeURIComponent(fullPath);
    } catch (_err) {
      // Keep undecoded path if percent-encoding is malformed.
    }
  }
  const withoutHash = fullPath.split(/[?#]/)[0];
  const segments = withoutHash.split(/[/\\]+/).filter(Boolean);
  const fileName = segments.length ? segments[segments.length - 1] : withoutHash || trimmed;
  return { fileName, fullPath };
}

// Where a "(address)" ends. Addresses may contain balanced brackets of their own.
function closingParen(src, from) {
  let depth = 0;
  for (let i = from; i < src.length; i += 1) {
    if (src[i] === "(") depth += 1;
    else if (src[i] === ")") {
      if (!depth) return i;
      depth -= 1;
    }
  }
  return src.indexOf(")", from);
}

function linkTarget(raw) {
  const titled = raw.trim().match(/^(\S+)\s+(?:"[^"]*"|'[^']*')$/);
  return (titled ? titled[1] : raw).replace(/^<(.*)>$/, "$1");
}

// A bare web address, without the punctuation that ends the sentence around it.
function bareAddress(src, from) {
  const match = /^https?:\/\/[^\s<>`"]+/.exec(src.slice(from));
  if (!match || /[A-Za-z0-9]/.test(src[from - 1] || "")) return "";
  let url = match[0];
  for (;;) {
    const last = url[url.length - 1];
    const open = url.split("(").length;
    const extra = last === ")" && url.split(")").length > open;
    if (!extra && !/[.,;:!?'*_~\]]/.test(last)) return url;
    url = url.slice(0, -1);
  }
}

function buildLink(url, label) {
  const a = document.createElement("a");
  a.className = "link md-link";
  a.href = url;
  if (!url.startsWith("#")) {
    a.target = "_blank";
    a.rel = "noopener noreferrer";
  }
  if (label === null) a.textContent = url;
  else appendInline(a, label, true);
  return a;
}

const NEXT_SPECIAL = /[\\`[*_~!<$]|https?:\/\//g;

function appendInline(parent, text, inLink = false) {
  const src = String(text || "");
  let i = 0;

  const pushText = (s) => {
    s.split("\n").forEach((part, idx) => {
      if (idx > 0) parent.append(document.createElement("br"));
      if (part) parent.append(document.createTextNode(part));
    });
  };

  while (i < src.length) {
    // Formula
    const formula = formulaAt(src, i);
    if (formula) {
      if (formula.node) parent.append(formula.node);
      else pushText(formula.source.replaceAll("\v", "\n"));
      i = formula.end;
      continue;
    }

    // Escaped punctuation
    if (src[i] === "\\" && i + 1 < src.length && /[\\`*_{}[\]()#+\-.!~|$]/.test(src[i + 1])) {
      pushText(src[i + 1]);
      i += 2;
      continue;
    }

    // Inline code
    if (src[i] === "`") {
      const end = src.indexOf("`", i + 1);
      if (end > i + 1) {
        const code = document.createElement("code");
        code.className = "md-code-inline";
        code.textContent = src.slice(i + 1, end);
        parent.append(code);
        i = end + 1;
        continue;
      }
    }

    // Markdown image ![alt](url) — strictly allow only safe relative /api/files/artifact?... paths
    if (src[i] === "!" && src[i + 1] === "[") {
      const closeBracket = src.indexOf("]", i + 2);
      if (closeBracket >= i + 2 && src[closeBracket + 1] === "(") {
        const closeParen = closingParen(src, closeBracket + 2);
        if (closeParen > closeBracket + 2) {
          const alt = src.slice(i + 2, closeBracket);
          const rawUrl = linkTarget(src.slice(closeBracket + 2, closeParen));
          const artifactUrl = safeArtifactUrl(rawUrl);
          if (artifactUrl) {
            parent.append(buildArtifactFigure(alt, artifactUrl));
          } else if (alt.trim() && !isUnsafeScheme(rawUrl)) {
            pushText(alt.trim());
          }
          i = closeParen + 1;
          continue;
        }
      }
    }

    // Markdown link [label](url)
    if (src[i] === "[" && !inLink) {
      const closeBracket = src.indexOf("]", i + 1);
      if (closeBracket > i + 1 && src[closeBracket + 1] === "(") {
        const closeParen = closingParen(src, closeBracket + 2);
        if (closeParen > closeBracket + 2) {
          const label = src.slice(i + 1, closeBracket);
          const rawUrl = linkTarget(src.slice(closeBracket + 2, closeParen));
          const artifactUrl = safeArtifactUrl(rawUrl);
          if (artifactUrl) {
            const filename = artifactFilenameFromUrl(artifactUrl);
            const a = document.createElement("a");
            a.className = "link md-link chat-artifact-file-link";
            a.href = "#";
            a.setAttribute("role", "button");
            a.setAttribute("data-artifact-download", artifactUrl);
            a.setAttribute("data-artifact-filename", filename);
            appendInline(a, label || filename, true);
            parent.append(a);
            i = closeParen + 1;
            continue;
          }
          const url = safeLinkUrl(rawUrl);
          if (url) {
            parent.append(buildLink(url, label));
          } else {
            const nonHttp = formatNonHttpTarget(rawUrl);
            if (nonHttp) {
              const code = document.createElement("code");
              code.className = "md-code-inline";
              code.textContent = nonHttp.fileName;
              code.title = nonHttp.fullPath;
              parent.append(code);
            } else {
              pushText(label);
            }
          }
          i = closeParen + 1;
          continue;
        }
      }
    }

    // Bare address, with or without <angle brackets>
    if (!inLink && (src[i] === "h" || src[i] === "<")) {
      const angled = src[i] === "<";
      const found = bareAddress(src, i + (angled ? 1 : 0));
      const url = found ? safeLinkUrl(found) : "";
      const end = i + found.length + (angled ? 1 : 0);
      if (url && (!angled || src[end] === ">")) {
        const a = buildLink(url, null);
        a.textContent = found;
        parent.append(a);
        i = end + (angled ? 1 : 0);
        continue;
      }
    }

    // Strong (**text** or __text__)
    if ((src.startsWith("**", i) || src.startsWith("__", i)) && i + 4 <= src.length) {
      const marker = src.slice(i, i + 2);
      let end = src.indexOf(marker, i + 2);
      if (end > i + 2) {
        while (src[end + 2] === marker[0]) end += 1;
        const strong = document.createElement("strong");
        appendInline(strong, src.slice(i + 2, end), inLink);
        parent.append(strong);
        i = end + 2;
        continue;
      }
    }

    // Strikethrough (~~text~~)
    if (src.startsWith("~~", i) && i + 4 <= src.length) {
      const end = src.indexOf("~~", i + 2);
      if (end > i + 2) {
        const del = document.createElement("del");
        appendInline(del, src.slice(i + 2, end), inLink);
        parent.append(del);
        i = end + 2;
        continue;
      }
    }

    // Emphasis (*text*, or _text_ around whole words so file_names stay as they are)
    if ((src[i] === "*" || (src[i] === "_" && !/\w/.test(src[i - 1] || ""))) &&
        src[i + 1] !== src[i] && src[i + 1] !== " ") {
      const end = src.indexOf(src[i], i + 1);
      if (end > i + 1 && src[end - 1] !== " " && (src[i] === "*" || !/\w/.test(src[end + 1] || ""))) {
        const em = document.createElement("em");
        appendInline(em, src.slice(i + 1, end), inLink);
        parent.append(em);
        i = end + 1;
        continue;
      }
    }

    // Advance to next special character
    NEXT_SPECIAL.lastIndex = i + 1;
    const special = NEXT_SPECIAL.exec(src);
    const next = special ? special.index : src.length;
    pushText(src.slice(i, next));
    i = next;
  }
}

// Split on "|", but not on an escaped one or one inside inline code.
function splitTableRow(line) {
  const cells = [""];
  let code = false;
  for (let i = 0; i < line.length; i += 1) {
    const c = line[i];
    if (c === "\\" && line[i + 1] === "|") {
      cells[cells.length - 1] += "|";
      i += 1;
      continue;
    }
    if (c === "`") code = !code && line.indexOf("`", i + 1) > 0;
    if (c === "|" && !code) cells.push("");
    else cells[cells.length - 1] += c;
  }
  if (cells.length > 1 && !cells[0].trim()) cells.shift();
  if (cells.length > 1 && !cells[cells.length - 1].trim()) cells.pop();
  return cells.map((cell) => cell.trim());
}

function isTableSeparator(line) {
  if (!line.includes("-") || !(line.includes("|") || /-{3}/.test(line))) return false;
  return splitTableRow(line).every((c) => /^:?-+:?$/.test(c));
}

function cellAlignment(separator) {
  if (!separator || !separator.endsWith(":")) return "";
  return separator.startsWith(":") ? "is-center" : "is-end";
}

function isProseTable(headers, rows) {
  let totalChars = 0;
  let cellCount = 0;
  let longCells = 0;
  let multiWordCells = 0;

  for (const row of rows) {
    for (const cell of row) {
      const text = cell.trim();
      if (!text) continue;
      cellCount += 1;
      totalChars += text.length;
      if (text.length >= 34) longCells += 1;
      if (text.split(/\s+/).length >= 4) multiWordCells += 1;
    }
  }

  if (cellCount === 0) return false;
  const avg = totalChars / cellCount;
  if (longCells > 0 || avg >= 22) return true;
  if (headers.length >= 3 && multiWordCells >= rows.length) return true;
  return false;
}

function buildTable(headerLine, separatorLine, bodyLines, charts) {
  const headers = splitTableRow(headerLine);
  const aligned = splitTableRow(separatorLine).map(cellAlignment);
  const rows = bodyLines.map((line) => {
    const cells = splitTableRow(line);
    if (cells.length !== headers.length) charts = false;
    while (cells.length < headers.length) cells.push("");
    return cells.slice(0, headers.length);
  });

  const prose = isProseTable(headers, rows);
  const wrap = document.createElement("div");
  wrap.className = prose ? "md-table-wrap is-prose-wrap" : "md-table-wrap";

  const table = document.createElement("table");
  table.className = prose ? "md-table is-prose-table" : "md-table";

  const thead = document.createElement("thead");
  const headRow = document.createElement("tr");
  headers.forEach((h, idx) => {
    const th = document.createElement("th");
    th.scope = "col";
    if (aligned[idx]) th.className = aligned[idx];
    appendInline(th, h);
    headRow.append(th);
  });
  thead.append(headRow);
  table.append(thead);

  const tbody = document.createElement("tbody");
  for (const row of rows) {
    const tr = document.createElement("tr");
    row.forEach((cell, idx) => {
      const td = document.createElement("td");
      td.setAttribute("data-label", headers[idx] || "");
      if (aligned[idx]) td.className = aligned[idx];
      appendInline(td, cell);
      tr.append(td);
    });
    tbody.append(tr);
  }
  table.append(tbody);
  wrap.append(table);
  const chart = charts && !prose && aligned.length === headers.length && tableChart(headers, rows);
  return { wrap, chart };
}

const LIST_ITEM = /^( *)([-*+]|\d{1,9}[.)])(?:\s+(.*)|$)/;
const MAX_DEPTH = 12;

function indentOf(line) {
  return line.length - line.trimStart().length;
}

function isBlockStarter(lines, idx) {
  const line = lines[idx];
  if (!line || !line.trim()) return true;
  const trimmed = line.trim();
  if (/^(```|~~~)/.test(trimmed)) return true;
  if (/^#{1,6}\s+/.test(trimmed)) return true;
  if (/^>\s?/.test(trimmed)) return true;
  if (/^(?:[-*+]|\d{1,9}[.)])\s+/.test(trimmed)) return true;
  if (/^(-{3,}|\*{3,}|_{3,})$/.test(trimmed)) return true;
  if (matchStandaloneArtifactImage(trimmed) || isFormulaLine(trimmed)) return true;
  if (trimmed.includes("|") && idx + 1 < lines.length && isTableSeparator(lines[idx + 1])) {
    return true;
  }
  return false;
}

// The copy button is handled in chat-actions.js, so this file stays free of side effects.
function buildCode(lang, text) {
  const box = document.createElement("div");
  box.className = "md-code";
  const bar = document.createElement("div");
  bar.className = "md-code-bar";
  const name = document.createElement("span");
  name.className = "md-code-lang";
  name.textContent = lang || "text";
  const copy = document.createElement("button");
  copy.type = "button";
  copy.className = "md-code-copy";
  copy.setAttribute("data-copy-code", "");
  copy.setAttribute("aria-label", "Copy code");
  copy.textContent = "Copy";
  bar.append(name, copy);
  const pre = document.createElement("pre");
  pre.className = "md-pre";
  pre.tabIndex = 0;
  const code = document.createElement("code");
  if (lang) code.dataset.lang = lang;
  code.textContent = text;
  pre.append(code);
  box.append(bar, pre);
  return box;
}

function appendLines(parent, textLines, breaks) {
  appendInline(parent, textLines.map((line) => line.trim()).join(breaks ? "\n" : " "));
}

// One list and everything indented below its items. Returns the line after it.
function appendList(frag, lines, start, breaks, depth) {
  const first = lines[start].match(LIST_ITEM);
  const base = first[1].length;
  const ordered = /\d/.test(first[2]);
  const list = document.createElement(ordered ? "ol" : "ul");
  list.className = "md-list";
  if (ordered && Number.parseInt(first[2], 10) > 1) list.start = Number.parseInt(first[2], 10);

  let i = start;
  while (i < lines.length) {
    const item = lines[i].match(LIST_ITEM);
    if (!item || item[1].length > base + 1 || /\d/.test(item[2]) !== ordered) break;
    const head = [item[3] || ""];
    const rest = [];
    i += 1;
    while (i < lines.length) {
      const line = lines[i];
      if (!line.trim()) {
        const next = lines.slice(i).find((l) => l.trim()) || "";
        if (indentOf(next) < base + 2) break;
        rest.push("");
      } else if (indentOf(line) >= base + 2) {
        if (rest.length || isBlockStarter(lines, i)) rest.push(line);
        else head.push(line);
      } else if (!rest.length && !isBlockStarter(lines, i)) {
        head.push(line);
      } else break;
      i += 1;
    }
    list.append(buildListItem(head, rest, breaks, depth));
    // Blank lines between items do not end the list.
    let after = i;
    while (after < lines.length && !lines[after].trim()) after += 1;
    const next = after > i && after < lines.length ? lines[after].match(LIST_ITEM) : null;
    if (next && next[1].length <= base + 1 && /\d/.test(next[2]) === ordered) i = after;
  }
  frag.append(list);
  return i;
}

function buildListItem(head, rest, breaks, depth) {
  const li = document.createElement("li");
  const task = head[0].match(/^\[([ xX])\]\s+(.*)$/);
  if (task) {
    li.className = "md-task";
    const box = document.createElement("input");
    box.type = "checkbox";
    box.disabled = true;
    box.checked = task[1] !== " ";
    box.setAttribute("aria-label", box.checked ? "Done" : "Not done");
    li.append(box);
    head[0] = task[2];
  }
  appendLines(li, head, breaks);
  const indents = rest.filter((l) => l.trim()).map(indentOf);
  if (indents.length) {
    const cut = Math.min(...indents);
    li.append(renderBlocks(rest.map((l) => l.slice(cut)), breaks, depth + 1));
  }
  return li;
}

// `breaks` keeps single line breaks, as people and models write them in chat. Leave it off for
// files that wrap their lines at a fixed width.
export function renderMarkdown(rawText, { breaks = false, charts = false } = {}) {
  const lines = String(rawText || "")
    .replace(/\r\n?/g, "\n")
    .split("\n")
    .map((line) => line.replace(/^[ \t]+/, (space) => space.replace(/\t/g, "    ")));
  return renderBlocks(joinFormulas(lines), breaks, 0, charts);
}

function renderBlocks(lines, breaks, depth, charts = false) {
  const frag = document.createDocumentFragment();
  let chartCount = 0;
  let i = 0;

  while (i < lines.length) {
    const line = lines[i];
    const trimmed = line.trim();

    if (!trimmed) {
      i += 1;
      continue;
    }

    // Fenced code block
    const fence = trimmed.match(/^(`{3,}|~{3,})\s*([^\s`]*)[^`]*$/);
    if (fence) {
      const margin = indentOf(line);
      const closing = new RegExp("^" + fence[1][0] + "{" + fence[1].length + ",}$");
      i += 1;
      const codeLines = [];
      while (i < lines.length && !closing.test(lines[i].trim())) {
        codeLines.push(lines[i].slice(Math.min(margin, indentOf(lines[i]))));
        i += 1;
      }
      if (i < lines.length) i += 1;
      frag.append(buildCode(fence[2].slice(0, 32), codeLines.join("\n")));
      continue;
    }

    // Horizontal rule
    if (/^(-{3,}|\*{3,}|_{3,})$/.test(trimmed)) {
      const hr = document.createElement("hr");
      hr.className = "md-hr";
      frag.append(hr);
      i += 1;
      continue;
    }

    // Standalone safe artifact image figure
    const standaloneImg = matchStandaloneArtifactImage(trimmed);
    if (standaloneImg) {
      frag.append(buildArtifactFigure(standaloneImg.alt, standaloneImg.url));
      i += 1;
      continue;
    }

    // Heading
    const headingMatch = trimmed.match(/^(#{1,6})\s+(.*)$/);
    if (headingMatch) {
      const level = Math.min(4, headingMatch[1].length + 1);
      const heading = document.createElement("h" + level);
      heading.className = "md-heading md-h" + level;
      appendInline(heading, headingMatch[2].replace(/(?:^|\s+)#+\s*$/, ""));
      frag.append(heading);
      i += 1;
      continue;
    }

    // Table
    if (trimmed.includes("|") && i + 1 < lines.length && isTableSeparator(lines[i + 1])) {
      const [headerLine, separatorLine] = [lines[i], lines[i + 1]];
      i += 2;
      const bodyLines = [];
      while (i < lines.length && lines[i].trim() && lines[i].includes("|")) {
        bodyLines.push(lines[i]);
        i += 1;
      }
      const { wrap, chart } = buildTable(headerLine, separatorLine, bodyLines, charts && chartCount < 3);
      frag.append(wrap);
      if (chart) {
        frag.append(chart);
        chartCount++;
      }
      continue;
    }

    // Blockquote
    if (/^>\s?/.test(trimmed) && depth < MAX_DEPTH) {
      const quoteLines = [];
      while (i < lines.length && /^>\s?/.test(lines[i].trim())) {
        quoteLines.push(lines[i].trim().replace(/^>\s?/, ""));
        i += 1;
      }
      const bq = document.createElement("blockquote");
      bq.className = "md-quote";
      bq.append(renderBlocks(quoteLines, breaks, depth + 1));
      frag.append(bq);
      continue;
    }

    // List
    if (LIST_ITEM.test(line) && depth < MAX_DEPTH) {
      i = appendList(frag, lines, i, breaks, depth);
      continue;
    }

    // Paragraph. The first line always belongs to it, even past the nesting limit. A formula on a
    // line of its own is one by itself.
    const paraLines = [line];
    const alone = isFormulaLine(trimmed);
    i += 1;
    while (!alone && i < lines.length && !isBlockStarter(lines, i)) {
      paraLines.push(lines[i]);
      i += 1;
    }
    const p = document.createElement("p");
    p.className = "md-p";
    appendLines(p, paraLines, breaks);
    frag.append(p);
  }

  return frag;
}
