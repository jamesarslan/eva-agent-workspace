// Safe Markdown formatter that builds DOM nodes directly and never parses HTML strings.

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

function appendInline(parent, text) {
  const src = String(text || "");
  let i = 0;

  const pushText = (s) => {
    if (s) parent.append(document.createTextNode(s));
  };

  while (i < src.length) {
    // Escaped punctuation
    if (src[i] === "\\" && i + 1 < src.length && /[\\`*_{}[\]()#+\-.!~|]/.test(src[i + 1])) {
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
        const closeParen = src.indexOf(")", closeBracket + 2);
        if (closeParen > closeBracket + 2) {
          const alt = src.slice(i + 2, closeBracket);
          const rawUrl = src.slice(closeBracket + 2, closeParen);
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
    if (src[i] === "[") {
      const closeBracket = src.indexOf("]", i + 1);
      if (closeBracket > i + 1 && src[closeBracket + 1] === "(") {
        const closeParen = src.indexOf(")", closeBracket + 2);
        if (closeParen > closeBracket + 2) {
          const label = src.slice(i + 1, closeBracket);
          const rawUrl = src.slice(closeBracket + 2, closeParen);
          const artifactUrl = safeArtifactUrl(rawUrl);
          if (artifactUrl) {
            const filename = artifactFilenameFromUrl(artifactUrl);
            const a = document.createElement("a");
            a.className = "link md-link chat-artifact-file-link";
            a.href = "#";
            a.setAttribute("role", "button");
            a.setAttribute("data-artifact-download", artifactUrl);
            a.setAttribute("data-artifact-filename", filename);
            appendInline(a, label || filename);
            parent.append(a);
            i = closeParen + 1;
            continue;
          }
          const url = safeLinkUrl(rawUrl);
          if (url) {
            const a = document.createElement("a");
            a.className = "link md-link";
            a.href = url;
            if (!url.startsWith("#")) {
              a.target = "_blank";
              a.rel = "noopener noreferrer";
            }
            appendInline(a, label);
            parent.append(a);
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

    // Strong (**text** or __text__)
    if ((src.startsWith("**", i) || src.startsWith("__", i)) && i + 4 <= src.length) {
      const marker = src.slice(i, i + 2);
      const end = src.indexOf(marker, i + 2);
      if (end > i + 2) {
        const strong = document.createElement("strong");
        appendInline(strong, src.slice(i + 2, end));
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
        appendInline(del, src.slice(i + 2, end));
        parent.append(del);
        i = end + 2;
        continue;
      }
    }

    // Emphasis (*text*)
    if (src[i] === "*" && src[i + 1] !== "*" && src[i + 1] !== " ") {
      const end = src.indexOf("*", i + 1);
      if (end > i + 1 && src[end - 1] !== " ") {
        const em = document.createElement("em");
        appendInline(em, src.slice(i + 1, end));
        parent.append(em);
        i = end + 1;
        continue;
      }
    }

    // Advance to next special character
    let next = i + 1;
    while (next < src.length && !/[\\`[*_~!]/.test(src[next])) {
      next += 1;
    }
    pushText(src.slice(i, next));
    i = next;
  }
}

function splitTableRow(line) {
  let trimmed = line.trim();
  if (trimmed.startsWith("|")) trimmed = trimmed.slice(1);
  if (trimmed.endsWith("|")) trimmed = trimmed.slice(0, -1);
  return trimmed.split("|").map((cell) => cell.trim());
}

function isTableSeparator(line) {
  const trimmed = line.trim();
  if (!trimmed.includes("-")) return false;
  const cells = splitTableRow(trimmed);
  if (!cells.length) return false;
  return cells.every((c) => /^:?-{3,}:?$/.test(c));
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

function buildTable(headerLine, bodyLines) {
  const headers = splitTableRow(headerLine);
  const rows = bodyLines.map((line) => {
    const cells = splitTableRow(line);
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
  for (const h of headers) {
    const th = document.createElement("th");
    th.scope = "col";
    appendInline(th, h);
    headRow.append(th);
  }
  thead.append(headRow);
  table.append(thead);

  const tbody = document.createElement("tbody");
  for (const row of rows) {
    const tr = document.createElement("tr");
    row.forEach((cell, idx) => {
      const td = document.createElement("td");
      td.setAttribute("data-label", headers[idx] || "");
      appendInline(td, cell);
      tr.append(td);
    });
    tbody.append(tr);
  }
  table.append(tbody);
  wrap.append(table);
  return wrap;
}

function isBlockStarter(lines, idx) {
  const line = lines[idx];
  if (!line || !line.trim()) return true;
  const trimmed = line.trim();
  if (/^```/.test(trimmed)) return true;
  if (/^#{1,6}\s+/.test(trimmed)) return true;
  if (/^>\s?/.test(trimmed)) return true;
  if (/^[-*+]\s+/.test(trimmed)) return true;
  if (/^\d+\.\s+/.test(trimmed)) return true;
  if (/^(-{3,}|\*{3,}|_{3,})$/.test(trimmed)) return true;
  if (matchStandaloneArtifactImage(trimmed)) return true;
  if (trimmed.includes("|") && idx + 1 < lines.length && isTableSeparator(lines[idx + 1])) {
    return true;
  }
  return false;
}

export function renderMarkdown(rawText) {
  const frag = document.createDocumentFragment();
  const normalized = String(rawText || "").replace(/\r\n?/g, "\n");
  const lines = normalized.split("\n");
  let i = 0;

  while (i < lines.length) {
    const line = lines[i];
    const trimmed = line.trim();

    if (!trimmed) {
      i += 1;
      continue;
    }

    // Fenced code block
    const fenceMatch = trimmed.match(/^```([a-zA-Z0-9_-]*)/);
    if (fenceMatch) {
      const lang = fenceMatch[1] || "";
      i += 1;
      const codeLines = [];
      while (i < lines.length && !lines[i].trim().startsWith("```")) {
        codeLines.push(lines[i]);
        i += 1;
      }
      if (i < lines.length) i += 1;

      const pre = document.createElement("pre");
      pre.className = "md-pre";
      const code = document.createElement("code");
      if (lang) code.dataset.lang = lang;
      code.textContent = codeLines.join("\n");
      pre.append(code);
      frag.append(pre);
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
      const headerLine = lines[i];
      i += 2;
      const bodyLines = [];
      while (i < lines.length && lines[i].trim() && lines[i].includes("|")) {
        bodyLines.push(lines[i]);
        i += 1;
      }
      frag.append(buildTable(headerLine, bodyLines));
      continue;
    }

    // Blockquote
    if (/^>\s?/.test(trimmed)) {
      const quoteLines = [];
      while (i < lines.length && /^>\s?/.test(lines[i].trim())) {
        quoteLines.push(lines[i].trim().replace(/^>\s?/, ""));
        i += 1;
      }
      const bq = document.createElement("blockquote");
      bq.className = "md-quote";
      bq.append(renderMarkdown(quoteLines.join("\n")));
      frag.append(bq);
      continue;
    }

    // Unordered list
    if (/^[-*+]\s+/.test(trimmed)) {
      const ul = document.createElement("ul");
      ul.className = "md-list";
      while (i < lines.length && /^[-*+]\s+/.test(lines[i].trim())) {
        const li = document.createElement("li");
        appendInline(li, lines[i].trim().replace(/^[-*+]\s+/, ""));
        ul.append(li);
        i += 1;
      }
      frag.append(ul);
      continue;
    }

    // Ordered list
    if (/^\d+\.\s+/.test(trimmed)) {
      const ol = document.createElement("ol");
      ol.className = "md-list";
      const numMatch = trimmed.match(/^(\d+)\.\s+/);
      const startNum = numMatch ? Number.parseInt(numMatch[1], 10) : 1;
      if (Number.isFinite(startNum) && startNum > 1) {
        ol.start = startNum;
      }
      while (i < lines.length && /^\d+\.\s+/.test(lines[i].trim())) {
        const li = document.createElement("li");
        appendInline(li, lines[i].trim().replace(/^\d+\.\s+/, ""));
        ol.append(li);
        i += 1;
      }
      frag.append(ol);
      continue;
    }

    // Paragraph
    const paraLines = [];
    while (i < lines.length && !isBlockStarter(lines, i)) {
      paraLines.push(lines[i].trim());
      i += 1;
    }
    if (paraLines.length) {
      const p = document.createElement("p");
      p.className = "md-p";
      paraLines.forEach((pLine, idx) => {
        if (idx > 0) p.append(document.createTextNode(" "));
        appendInline(p, pLine);
      });
      frag.append(p);
    } else {
      i += 1;
    }
  }

  return frag;
}
