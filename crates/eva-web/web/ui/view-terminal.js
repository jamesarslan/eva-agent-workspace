// Interactive Web Terminal view: pure-ESM, strict-CSP (style-src 'self') VT100/ANSI renderer over WebSocket.

import { announce, clear, el } from "./dom.js";
import { chip, mark, notice, panel, skeleton } from "./components.js";
import { visiting } from "./visit.js";

const MAX_SCROLLBACK = 1500;
const MIN_COLS = 40;
const MAX_COLS = 240;
const MIN_ROWS = 12;
const MAX_ROWS = 80;
const URL_RE = new RegExp("\\bhttps?:" + "//[^\\s<>\"'\\)\\]\\}]+", "g");

const ANSI16_RGB = [
  [72, 79, 88],
  [255, 123, 114],
  [63, 185, 80],
  [210, 153, 34],
  [88, 166, 255],
  [188, 140, 255],
  [57, 197, 207],
  [177, 186, 196],
  [110, 118, 129],
  [255, 161, 152],
  [86, 211, 100],
  [227, 179, 65],
  [121, 192, 255],
  [210, 168, 255],
  [86, 212, 221],
  [240, 246, 252],
];

function rgbToAnsi16(r, g, b) {
  let best = 7;
  let bestDist = Infinity;
  for (let i = 0; i < ANSI16_RGB.length; i += 1) {
    const [ar, ag, ab] = ANSI16_RGB[i];
    const dr = r - ar;
    const dg = g - ag;
    const db = b - ab;
    const dist = dr * dr + dg * dg + db * db;
    if (dist < bestDist) {
      bestDist = dist;
      best = i;
    }
  }
  return best;
}

function ansi256To16(n) {
  if (n < 0) return -1;
  if (n < 16) return n;
  if (n < 232) {
    const idx = n - 16;
    const r = Math.floor(idx / 36);
    const g = Math.floor((idx % 36) / 6);
    const b = idx % 6;
    const levels = [0, 95, 135, 175, 215, 255];
    return rgbToAnsi16(levels[r], levels[g], levels[b]);
  }
  const gray = 8 + (n - 232) * 10;
  return rgbToAnsi16(gray, gray, gray);
}

function defaultAttr() {
  return {
    fg: -1,
    bg: -1,
    bold: false,
    dim: false,
    italic: false,
    underline: false,
    inverse: false,
  };
}

function attrKey(a) {
  return (
    a.fg +
    "," +
    a.bg +
    "," +
    (a.bold ? 1 : 0) +
    (a.dim ? 1 : 0) +
    (a.italic ? 1 : 0) +
    (a.underline ? 1 : 0) +
    (a.inverse ? 1 : 0)
  );
}

function attrClass(a) {
  const cls = [];
  if (a.fg >= 0 && a.fg <= 15) cls.push("ansi-fg-" + a.fg);
  if (a.bg >= 0 && a.bg <= 15) cls.push("ansi-bg-" + a.bg);
  if (a.bold) cls.push("ansi-bold");
  if (a.dim) cls.push("ansi-dim");
  if (a.italic) cls.push("ansi-italic");
  if (a.underline) cls.push("ansi-underline");
  if (a.inverse) cls.push("ansi-inverse");
  return cls.join(" ");
}

function makeBlankCell(attr = null) {
  const a = attr || defaultAttr();
  return {
    ch: " ",
    fg: a.fg,
    bg: a.bg,
    bold: a.bold,
    dim: a.dim,
    italic: a.italic,
    underline: a.underline,
    inverse: a.inverse,
  };
}

function makeBlankRow(cols) {
  const row = new Array(cols);
  for (let i = 0; i < cols; i += 1) row[i] = makeBlankCell();
  return row;
}

function safeTerminalUrl(raw) {
  if (typeof raw !== "string") return "";
  const trimmed = raw.trim().replace(/[.,;:!?]+$/, "");
  if (!trimmed) return "";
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

export class AnsiScreenBuffer {
  constructor(cols = 80, rows = 24) {
    this.cols = Math.max(MIN_COLS, Math.min(MAX_COLS, cols));
    this.rows = Math.max(MIN_ROWS, Math.min(MAX_ROWS, rows));
    this.scrollback = [];
    this.grid = Array.from({ length: this.rows }, () => makeBlankRow(this.cols));
    this.savedMain = null;
    this.usingAlt = false;
    this.cursorRow = 0;
    this.cursorCol = 0;
    this.savedCursor = { row: 0, col: 0 };
    this.wrapPending = false;
    this.cursorVisible = true;
    this.attr = defaultAttr();
    this.parserState = "normal";
    this.csiBuf = "";
    this.recentPlain = "";
    this.detectedUrls = [];
  }

  clear() {
    this.scrollback = [];
    this.grid = Array.from({ length: this.rows }, () => makeBlankRow(this.cols));
    this.cursorRow = 0;
    this.cursorCol = 0;
    this.wrapPending = false;
    this.recentPlain = "";
    this.detectedUrls = [];
  }

  resize(nextCols, nextRows) {
    const cols = Math.max(MIN_COLS, Math.min(MAX_COLS, Math.floor(nextCols) || 80));
    const rows = Math.max(MIN_ROWS, Math.min(MAX_ROWS, Math.floor(nextRows) || 24));
    if (cols === this.cols && rows === this.rows) return false;
    const resized = [];
    for (let r = 0; r < rows; r += 1) {
      const oldRow = this.grid[r];
      const newRow = makeBlankRow(cols);
      if (oldRow) {
        const len = Math.min(cols, oldRow.length);
        for (let c = 0; c < len; c += 1) newRow[c] = oldRow[c];
      }
      resized.push(newRow);
    }
    this.cols = cols;
    this.rows = rows;
    this.grid = resized;
    this.cursorRow = Math.max(0, Math.min(rows - 1, this.cursorRow));
    this.cursorCol = Math.max(0, Math.min(cols - 1, this.cursorCol));
    this.wrapPending = false;
    return true;
  }

  scrollUp() {
    const top = this.grid.shift();
    if (!this.usingAlt && top) {
      this.scrollback.push(top);
      if (this.scrollback.length > MAX_SCROLLBACK) {
        this.scrollback.splice(0, this.scrollback.length - MAX_SCROLLBACK);
      }
    }
    this.grid.push(makeBlankRow(this.cols));
  }

  lineFeed() {
    this.wrapPending = false;
    if (this.cursorRow >= this.rows - 1) {
      this.scrollUp();
    } else {
      this.cursorRow += 1;
    }
  }

  putChar(ch) {
    if (this.wrapPending) {
      this.cursorCol = 0;
      this.lineFeed();
    }
    if (this.cursorRow < 0) this.cursorRow = 0;
    if (this.cursorRow >= this.rows) this.cursorRow = this.rows - 1;
    if (this.cursorCol < 0) this.cursorCol = 0;
    if (this.cursorCol >= this.cols) this.cursorCol = this.cols - 1;
    this.grid[this.cursorRow][this.cursorCol] = {
      ch,
      fg: this.attr.fg,
      bg: this.attr.bg,
      bold: this.attr.bold,
      dim: this.attr.dim,
      italic: this.attr.italic,
      underline: this.attr.underline,
      inverse: this.attr.inverse,
    };
    if (this.cursorCol >= this.cols - 1) {
      this.wrapPending = true;
    } else {
      this.cursorCol += 1;
    }
  }

  applySgr(params) {
    const nums = params.length ? params : [0];
    for (let i = 0; i < nums.length; i += 1) {
      const code = nums[i];
      if (code === 0) {
        this.attr = defaultAttr();
      } else if (code === 1) {
        this.attr.bold = true;
      } else if (code === 2) {
        this.attr.dim = true;
      } else if (code === 3) {
        this.attr.italic = true;
      } else if (code === 4) {
        this.attr.underline = true;
      } else if (code === 7) {
        this.attr.inverse = true;
      } else if (code === 22) {
        this.attr.bold = false;
        this.attr.dim = false;
      } else if (code === 23) {
        this.attr.italic = false;
      } else if (code === 24) {
        this.attr.underline = false;
      } else if (code === 27) {
        this.attr.inverse = false;
      } else if (code >= 30 && code <= 37) {
        this.attr.fg = code - 30;
      } else if (code === 39) {
        this.attr.fg = -1;
      } else if (code >= 40 && code <= 47) {
        this.attr.bg = code - 40;
      } else if (code === 49) {
        this.attr.bg = -1;
      } else if (code >= 90 && code <= 97) {
        this.attr.fg = code - 90 + 8;
      } else if (code >= 100 && code <= 107) {
        this.attr.bg = code - 100 + 8;
      } else if (code === 38 || code === 48) {
        const isFg = code === 38;
        const mode = nums[i + 1];
        if (mode === 5 && i + 2 < nums.length) {
          const mapped = ansi256To16(nums[i + 2]);
          if (isFg) this.attr.fg = mapped;
          else this.attr.bg = mapped;
          i += 2;
        } else if (mode === 2 && i + 4 < nums.length) {
          const mapped = rgbToAnsi16(nums[i + 2], nums[i + 3], nums[i + 4]);
          if (isFg) this.attr.fg = mapped;
          else this.attr.bg = mapped;
          i += 4;
        }
      }
    }
  }

  enterAltScreen() {
    if (this.usingAlt) return;
    this.savedMain = {
      grid: this.grid,
      cursorRow: this.cursorRow,
      cursorCol: this.cursorCol,
      wrapPending: this.wrapPending,
    };
    this.usingAlt = true;
    this.grid = Array.from({ length: this.rows }, () => makeBlankRow(this.cols));
    this.cursorRow = 0;
    this.cursorCol = 0;
    this.wrapPending = false;
  }

  exitAltScreen() {
    if (!this.usingAlt || !this.savedMain) return;
    this.grid = this.savedMain.grid;
    this.cursorRow = Math.min(this.rows - 1, this.savedMain.cursorRow);
    this.cursorCol = Math.min(this.cols - 1, this.savedMain.cursorCol);
    this.wrapPending = false;
    this.savedMain = null;
    this.usingAlt = false;
  }

  handleCsi(raw, finalChar) {
    const isPrivate = raw.startsWith("?");
    const body = isPrivate ? raw.slice(1) : raw;
    const parts = body === "" ? [] : body.split(";").map((s) => (s === "" ? 0 : parseInt(s, 10) || 0));
    const p0 = parts[0] || 0;
    const p1 = parts[1] || 0;

    if (isPrivate) {
      if (finalChar === "h") {
        if (parts.includes(1049) || parts.includes(1047) || parts.includes(47)) {
          this.enterAltScreen();
        }
        if (parts.includes(25)) this.cursorVisible = true;
      } else if (finalChar === "l") {
        if (parts.includes(1049) || parts.includes(1047) || parts.includes(47)) {
          this.exitAltScreen();
        }
        if (parts.includes(25)) this.cursorVisible = false;
      }
      return;
    }

    switch (finalChar) {
      case "m":
        this.applySgr(parts);
        break;
      case "A":
        this.wrapPending = false;
        this.cursorRow = Math.max(0, this.cursorRow - (p0 || 1));
        break;
      case "B":
        this.wrapPending = false;
        this.cursorRow = Math.min(this.rows - 1, this.cursorRow + (p0 || 1));
        break;
      case "C":
        this.wrapPending = false;
        this.cursorCol = Math.min(this.cols - 1, this.cursorCol + (p0 || 1));
        break;
      case "D":
        this.wrapPending = false;
        this.cursorCol = Math.max(0, this.cursorCol - (p0 || 1));
        break;
      case "E":
        this.wrapPending = false;
        this.cursorRow = Math.min(this.rows - 1, this.cursorRow + (p0 || 1));
        this.cursorCol = 0;
        break;
      case "F":
        this.wrapPending = false;
        this.cursorRow = Math.max(0, this.cursorRow - (p0 || 1));
        this.cursorCol = 0;
        break;
      case "G":
        this.wrapPending = false;
        this.cursorCol = Math.max(0, Math.min(this.cols - 1, (p0 || 1) - 1));
        break;
      case "H":
      case "f":
        this.wrapPending = false;
        this.cursorRow = Math.max(0, Math.min(this.rows - 1, (p0 || 1) - 1));
        this.cursorCol = Math.max(0, Math.min(this.cols - 1, (p1 || 1) - 1));
        break;
      case "J":
        this.wrapPending = false;
        if (p0 === 2 || p0 === 3) {
          this.grid = Array.from({ length: this.rows }, () => makeBlankRow(this.cols));
          if (p0 === 3) this.scrollback = [];
        } else if (p0 === 1) {
          for (let r = 0; r < this.cursorRow; r += 1) this.grid[r] = makeBlankRow(this.cols);
          for (let c = 0; c <= this.cursorCol; c += 1) this.grid[this.cursorRow][c] = makeBlankCell();
        } else {
          for (let c = this.cursorCol; c < this.cols; c += 1) this.grid[this.cursorRow][c] = makeBlankCell();
          for (let r = this.cursorRow + 1; r < this.rows; r += 1) this.grid[r] = makeBlankRow(this.cols);
        }
        break;
      case "K":
        this.wrapPending = false;
        if (p0 === 2) {
          this.grid[this.cursorRow] = makeBlankRow(this.cols);
        } else if (p0 === 1) {
          for (let c = 0; c <= this.cursorCol; c += 1) this.grid[this.cursorRow][c] = makeBlankCell();
        } else {
          for (let c = this.cursorCol; c < this.cols; c += 1) this.grid[this.cursorRow][c] = makeBlankCell();
        }
        break;
      case "L": {
        const count = Math.max(1, p0 || 1);
        for (let i = 0; i < count; i += 1) {
          this.grid.splice(this.cursorRow, 0, makeBlankRow(this.cols));
          this.grid.pop();
        }
        break;
      }
      case "M": {
        const count = Math.max(1, p0 || 1);
        for (let i = 0; i < count; i += 1) {
          this.grid.splice(this.cursorRow, 1);
          this.grid.push(makeBlankRow(this.cols));
        }
        break;
      }
      case "P": {
        const count = Math.max(1, p0 || 1);
        const row = this.grid[this.cursorRow];
        row.splice(this.cursorCol, count);
        while (row.length < this.cols) row.push(makeBlankCell());
        break;
      }
      case "X": {
        const count = Math.max(1, p0 || 1);
        const row = this.grid[this.cursorRow];
        for (let c = this.cursorCol; c < Math.min(this.cols, this.cursorCol + count); c += 1) {
          row[c] = makeBlankCell();
        }
        break;
      }
      case "s":
        this.savedCursor = { row: this.cursorRow, col: this.cursorCol };
        break;
      case "u":
        this.cursorRow = Math.min(this.rows - 1, this.savedCursor.row);
        this.cursorCol = Math.min(this.cols - 1, this.savedCursor.col);
        this.wrapPending = false;
        break;
      default:
        break;
    }
  }

  scanUrlsFromPlain(chunk) {
    if (!chunk) return;
    // Strip soft wraps only when looking for long unbroken URLs (e.g. OAuth links).
    this.recentPlain = (this.recentPlain + chunk).slice(-8192);
    const cleaned = this.recentPlain.replace(/\r/g, "");
    URL_RE.lastIndex = 0;
    let m;
    while ((m = URL_RE.exec(cleaned)) !== null) {
      const safe = safeTerminalUrl(m[0]);
      if (safe && !this.detectedUrls.includes(safe)) {
        this.detectedUrls.push(safe);
        if (this.detectedUrls.length > 8) this.detectedUrls.shift();
      }
    }
  }

  write(data) {
    const str = String(data || "");
    let plainBuf = "";
    for (let i = 0; i < str.length; i += 1) {
      const ch = str[i];
      const code = str.charCodeAt(i);

      if (this.parserState === "osc") {
        if (code === 7) {
          this.parserState = "normal";
        } else if (code === 27) {
          this.parserState = "osc_esc";
        }
        continue;
      }
      if (this.parserState === "osc_esc") {
        this.parserState = ch === "\\" ? "normal" : "osc";
        continue;
      }
      if (this.parserState === "esc") {
        if (ch === "[") {
          this.parserState = "csi";
          this.csiBuf = "";
        } else if (ch === "]") {
          this.parserState = "osc";
        } else if (ch === "(" || ch === ")") {
          this.parserState = "charset";
        } else if (ch === "7") {
          this.savedCursor = { row: this.cursorRow, col: this.cursorCol };
          this.parserState = "normal";
        } else if (ch === "8") {
          this.cursorRow = Math.min(this.rows - 1, this.savedCursor.row);
          this.cursorCol = Math.min(this.cols - 1, this.savedCursor.col);
          this.parserState = "normal";
        } else if (ch === "M") {
          if (this.cursorRow > 0) this.cursorRow -= 1;
          this.parserState = "normal";
        } else {
          this.parserState = "normal";
        }
        continue;
      }
      if (this.parserState === "charset") {
        this.parserState = "normal";
        continue;
      }
      if (this.parserState === "csi") {
        if (code >= 0x40 && code <= 0x7e) {
          this.handleCsi(this.csiBuf, ch);
          this.parserState = "normal";
          this.csiBuf = "";
        } else if (this.csiBuf.length < 64) {
          this.csiBuf += ch;
        } else {
          this.parserState = "normal";
          this.csiBuf = "";
        }
        continue;
      }

      // Normal state
      if (code === 27) {
        this.parserState = "esc";
      } else if (ch === "\r") {
        this.cursorCol = 0;
        this.wrapPending = false;
      } else if (ch === "\n" || code === 0x0b || code === 0x0c) {
        this.lineFeed();
        plainBuf += "\n";
      } else if (ch === "\b") {
        this.wrapPending = false;
        this.cursorCol = Math.max(0, this.cursorCol - 1);
      } else if (ch === "\t") {
        const nextTab = Math.min(this.cols - 1, ((this.cursorCol >> 3) + 1) << 3);
        while (this.cursorCol < nextTab) this.putChar(" ");
        plainBuf += " ";
      } else if (code < 0x20 || code === 0x7f) {
        // Ignore other control bytes.
      } else {
        this.putChar(ch);
        plainBuf += ch;
      }
    }
    if (plainBuf) this.scanUrlsFromPlain(plainBuf);
  }

  plainText() {
    const lines = [];
    for (const row of this.scrollback) {
      lines.push(row.map((c) => c.ch).join("").replace(/\s+$/, ""));
    }
    let lastNonEmpty = this.grid.length - 1;
    while (
      lastNonEmpty > 0 &&
      lastNonEmpty > this.cursorRow &&
      this.grid[lastNonEmpty].every((c) => c.ch === " ")
    ) {
      lastNonEmpty -= 1;
    }
    for (let r = 0; r <= lastNonEmpty; r += 1) {
      lines.push(this.grid[r].map((c) => c.ch).join("").replace(/\s+$/, ""));
    }
    return lines.join("\n");
  }
}

function renderStyledLine(row, cursorCol = -1) {
  const lineDiv = el("div", { class: "term-line" });
  const rawText = row.map((c) => c.ch).join("");
  const trimmedLen = rawText.replace(/\s+$/, "").length;
  const effectiveLen = Math.max(trimmedLen, cursorCol >= 0 ? cursorCol + 1 : 0);
  if (effectiveLen === 0) return lineDiv;

  // Detect clickable HTTP(S) URLs on this line.
  const urlSpans = [];
  URL_RE.lastIndex = 0;
  let match;
  while ((match = URL_RE.exec(rawText)) !== null) {
    const safe = safeTerminalUrl(match[0]);
    if (safe) {
      urlSpans.push({
        start: match.index,
        end: match.index + match[0].replace(/[.,;:!?]+$/, "").length,
        href: safe,
      });
    }
  }

  let col = 0;
  let urlIdx = 0;
  while (col < effectiveLen) {
    while (urlIdx < urlSpans.length && urlSpans[urlIdx].end <= col) {
      urlIdx += 1;
    }
    const activeUrl = urlIdx < urlSpans.length ? urlSpans[urlIdx] : null;
    if (activeUrl && col >= activeUrl.start && col < activeUrl.end && (cursorCol < activeUrl.start || cursorCol >= activeUrl.end)) {
      const linkText = rawText.slice(activeUrl.start, activeUrl.end);
      lineDiv.append(
        el("a", {
          class: "term-link",
          href: activeUrl.href,
          text: linkText,
          attrs: { target: "_blank", rel: "noopener noreferrer" },
        }),
      );
      col = activeUrl.end;
      continue;
    }

    if (col === cursorCol) {
      lineDiv.append(el("span", { class: "term-cursor", text: row[col].ch || " " }));
      col += 1;
      continue;
    }

    const cell = row[col];
    const key = attrKey(cell);
    let end = col + 1;
    const stopAt = activeUrl && activeUrl.start > col ? Math.min(effectiveLen, activeUrl.start) : effectiveLen;
    while (end < stopAt && end !== cursorCol && attrKey(row[end]) === key) {
      end += 1;
    }
    const segText = row
      .slice(col, end)
      .map((c) => c.ch)
      .join("");
    const cls = attrClass(cell);
    if (cls) {
      lineDiv.append(el("span", { class: cls, text: segText }));
    } else {
      lineDiv.append(document.createTextNode(segText));
    }
    col = end;
  }

  return lineDiv;
}

export function renderScreenBufferToDom(screenEl, buffer, showCursor = true) {
  if (!screenEl || !buffer) return;
  const frag = document.createDocumentFragment();
  for (const row of buffer.scrollback) {
    frag.append(renderStyledLine(row, -1));
  }
  let lastVisible = buffer.grid.length - 1;
  while (
    lastVisible > buffer.cursorRow &&
    buffer.grid[lastVisible].every((c) => c.ch === " ")
  ) {
    lastVisible -= 1;
  }
  for (let r = 0; r <= lastVisible; r += 1) {
    const cCol = showCursor && buffer.cursorVisible && r === buffer.cursorRow ? buffer.cursorCol : -1;
    frag.append(renderStyledLine(buffer.grid[r], cCol));
  }
  clear(screenEl);
  screenEl.append(frag);
}

export function keyEventToTerminalSequence(ev) {
  if (!ev) return "";
  if (ev.metaKey) return "";
  if (ev.ctrlKey && !ev.altKey) {
    const key = String(ev.key || "");
    if (key.length === 1) {
      const upper = key.toUpperCase().charCodeAt(0);
      if (upper >= 65 && upper <= 90) {
        return String.fromCharCode(upper - 64);
      }
      if (key === "[") return "\x1b";
      if (key === "\\") return "\x1c";
      if (key === "]") return "\x1d";
    }
    return "";
  }
  switch (ev.key) {
    case "Enter":
      return "\r";
    case "Backspace":
      return "\x7f";
    case "Tab":
      return "\t";
    case "Escape":
      return "\x1b";
    case "ArrowUp":
      return "\x1b[A";
    case "ArrowDown":
      return "\x1b[B";
    case "ArrowRight":
      return "\x1b[C";
    case "ArrowLeft":
      return "\x1b[D";
    case "Home":
      return "\x1b[H";
    case "End":
      return "\x1b[F";
    case "Delete":
      return "\x1b[3~";
    case "PageUp":
      return "\x1b[5~";
    case "PageDown":
      return "\x1b[6~";
    default:
      if (!ev.altKey && typeof ev.key === "string" && ev.key.length === 1) {
        return ev.key;
      }
      return "";
  }
}

export function terminalWebSocketUrl(sessionId) {
  const proto =
    typeof window !== "undefined" && window.location && window.location.protocol === "https:"
      ? "wss:"
      : "ws:";
  const host =
    typeof window !== "undefined" && window.location && window.location.host
      ? window.location.host
      : "localhost";
  return proto + "//" + host + "/ws/terminal/" + encodeURIComponent(sessionId);
}

function statusMarkState(status) {
  switch (status) {
    case "connected":
      return "ok";
    case "connecting":
      return "busy";
    case "exited":
      return "idle";
    case "error":
      return "down";
    default:
      return "idle";
  }
}

function statusLabel(session) {
  if (!session) return "";
  if (session.status === "connected") return "Connected";
  if (session.status === "connecting") return "Connecting…";
  if (session.status === "exited") {
    return typeof session.exitCode === "number" ? "Exited (" + session.exitCode + ")" : "Exited";
  }
  if (session.status === "error") return "Disconnected";
  return "Idle";
}

async function copyOutputText(text) {
  if (navigator.clipboard && typeof navigator.clipboard.writeText === "function") {
    try {
      await navigator.clipboard.writeText(text);
      return true;
    } catch (_err) {
      // Fall back below.
    }
  }
  return false;
}

/** A command goes to the computer whose Eva this is. */
const where = visiting || "this computer";

let activeResizeObserver = null;

export function detachTerminalObservers() {
  if (activeResizeObserver) {
    try {
      activeResizeObserver.disconnect();
    } catch (_err) {
      // Ignore disconnect errors.
    }
    activeResizeObserver = null;
  }
}

export function renderTerminal(
  root,
  {
    projectPanel = "",
    loading = false,
    enabled = true,
    error = "",
    presets = [],
    sessions = [],
    activeSessionId = "",
    launchingPreset = "",
    onLaunchPreset,
    onSelectSession,
    onCloseSession,
    onSendInput,
    onSendSignal,
    onResizeSession,
    onClearSession,
    onRetry,
  } = {},
) {
  detachTerminalObservers();
  clear(root);

  const page = el(
    "div",
    { class: "view terminal-view", id: "terminal-view" },
    el(
      "div",
      { class: "page-head" },
      el(
        "div",
        { class: "page-head-main" },
        el(projectPanel ? "h2" : "h1", { class: "title", text: projectPanel ? "Your terminal" : "Terminal", tabindex: -1 }),
        el("p", {
          class: "lede",
          text: projectPanel
            ? "New shells open in " + projectPanel + " on " + where + ". Only you type here. Shells stay open in Terminal when you switch panels."
            : "A command window on " + where + ". Shells stay open when you change page.",
        }),
      ),
    ),
  );

  if (loading && !presets.length && !sessions.length) {
    const p = panel("Loading terminal");
    p.body.append(skeleton(4, "terminal"));
    page.append(p.el);
    root.append(page);
    return;
  }

  if (error) {
    page.append(
      notice("danger", error, {
        title: "Terminal notice",
        actions: onRetry
          ? [el("button", { class: "btn sm", type: "button", text: "Try again", on: { click: onRetry } })]
          : [],
      }),
    );
  }

  if (!enabled) {
    page.append(
      notice(
        "warn",
        "The web terminal is turned off in this computer's Eva settings.",
        { title: "Terminal disabled" },
      ),
    );
    root.append(page);
    return;
  }

  const presetList =
    Array.isArray(presets) && presets.length
      ? presets
      : [
          { id: "shell", label: "New Shell", description: "Interactive shell", command_preview: "" },
          {
            id: "freehand-login-chatgpt",
            label: "FreeHand Login (ChatGPT)",
            description: "Sign in to FreeHand with ChatGPT",
            command_preview: "freehand login --no-browser",
          },
          {
            id: "freehand-login-anthropic",
            label: "FreeHand Login (Anthropic)",
            description: "Sign in to FreeHand with Anthropic",
            command_preview: "freehand login anthropic",
          },
          {
            id: "freehand-status",
            label: "FreeHand Status",
            description: "Check FreeHand sign-in and provider status",
            command_preview: "freehand status",
          },
          {
            id: "eva-plugins-list",
            label: "Eva Plugins",
            description: "List configured Eva plugins",
            command_preview: "eva plugins list",
          },
          {
            id: "eva-doctor",
            label: "Eva Doctor",
            description: "Run Eva diagnostics",
            command_preview: "eva doctor",
          },
        ];

  // Each tool keeps its own sign-in, so the buttons are grouped by tool.
  const presetButton = (preset, short) => {
    const titleParts = [preset.description, preset.command_preview].filter(Boolean);
    return el("button", {
      class: "btn sm terminal-preset-btn" + (preset.id === "shell" ? " primary" : ""),
      type: "button",
      disabled: Boolean(launchingPreset),
      text: launchingPreset === preset.id ? "Starting…" : short || preset.label || preset.id,
      attrs: {
        "data-terminal-preset": preset.id,
        ...(titleParts.length ? { title: titleParts.join(" — ") } : {}),
        ...(short ? { "aria-label": preset.label } : {}),
      },
      on: { click: () => onLaunchPreset && onLaunchPreset(preset.id) },
    });
  };
  const sessionList = Array.isArray(sessions) ? sessions : [];
  const shellPreset = presetList.find((p) => p.id === "shell");
  const presetGroups = [
    ["Sign in to", (p) => p.id.endsWith("-login")],
    ["Sign in to OMP", (p) => p.id.startsWith("omp-login-")],
    ["Sign in to FreeHand", (p) => p.id.startsWith("freehand-login-")],
    ["Check", (p) => p.id !== "shell" && !p.id.includes("-login")],
  ];
  const presetsRow = el(
    "div",
    { class: "terminal-presets", id: "terminal-presets" },
    // Without a session the window below has the button for a new shell.
    sessionList.length && shellPreset ? presetButton(shellPreset, "New shell") : null,
    presetGroups.map(([title, belongs]) => {
      const group = presetList.filter(belongs);
      return group.length ? el("div", { class: "terminal-preset-group", attrs: { role: "group", "aria-label": title } },
        el("span", { class: "terminal-presets-label", text: title }),
        group.map((p) => presetButton(p, title === "Check" ? "" : title === "Sign in to" ? p.label?.replace(/ Login$/, "")
          : p.label?.match(/\((.+)\)/)?.[1]))) : null;
    }),
  );
  if (!projectPanel) page.append(presetsRow);
  else if (sessionList.length) {
    page.append(el("div",{class:"studio-row"},
      el("button",{class:"btn sm",type:"button",text:launchingPreset?"Starting…":"New shell",
        disabled:Boolean(launchingPreset),on:{click:()=>onLaunchPreset?.("shell")}}),
      el("a",{class:"btn sm ghost",href:"#/terminal",text:"All terminals"})));
  }
  const activeSession =
    sessionList.find((s) => s && s.id === activeSessionId) || sessionList[0] || null;

  const workspaceWrap = el("div", { class: "terminal-workspace" });

  if (sessionList.length) {
    const tabs = el(
      "div",
      { class: "terminal-tabs", attrs: { role: "tablist", "aria-label": "Terminal sessions" } },
      sessionList.map((sess) => {
        const isActive = activeSession && sess.id === activeSession.id;
        return el(
          "div",
          {
            class: "terminal-tab" + (isActive ? " is-active" : ""),
            attrs: {
              role: "tab",
              tabindex: "0",
              "aria-selected": String(Boolean(isActive)),
              "data-terminal-tab": sess.id,
            },
            on: {
              click: () => onSelectSession && onSelectSession(sess.id),
              keydown: (ev) => {
                if (ev.key === "Enter" || ev.key === " ") {
                  ev.preventDefault();
                  if (onSelectSession) onSelectSession(sess.id);
                }
              },
            },
          },
          mark(statusMarkState(sess.status)),
          el("span", { text: sess.label || sess.shell || "Terminal" }),
          el("button", {
            class: "terminal-tab-close",
            type: "button",
            text: "×",
            attrs: { "aria-label": "Close " + (sess.label || "terminal") },
            on: {
              click: (ev) => {
                ev.stopPropagation();
                if (onCloseSession) onCloseSession(sess.id);
              },
            },
          }),
        );
      }),
    );

    const copyBtn = el("button", {
      class: "btn sm quiet",
      type: "button",
      id: "terminal-copy-btn",
      text: "Copy output",
      on: {
        click: async () => {
          if (!activeSession || !activeSession.buffer) return;
          const ok = await copyOutputText(activeSession.buffer.plainText());
          copyBtn.textContent = ok ? "Copied" : "Copy failed";
          announce(ok ? "Copied terminal output." : "Could not copy terminal output.");
          window.setTimeout(() => {
            copyBtn.textContent = "Copy output";
          }, 1500);
        },
      },
    });

    const actions = el(
      "div",
      { class: "terminal-actions" },
      el("button", {
        class: "btn sm",
        type: "button",
        id: "terminal-ctrlc-btn",
        disabled: !activeSession || activeSession.status !== "connected",
        text: "Ctrl+C",
        on: { click: () => activeSession && onSendSignal && onSendSignal(activeSession.id, "SIGINT") },
      }),
      el("button", {
        class: "btn sm quiet",
        type: "button",
        id: "terminal-clear-btn",
        disabled: !activeSession,
        text: "Clear",
        on: { click: () => activeSession && onClearSession && onClearSession(activeSession.id) },
      }),
      copyBtn,
      el("button", {
        class: "btn sm quiet",
        type: "button",
        id: "terminal-close-btn",
        disabled: !activeSession,
        text: "Close",
        on: { click: () => activeSession && onCloseSession && onCloseSession(activeSession.id) },
      }),
    );

    workspaceWrap.append(el("div", { class: "terminal-session-bar" }, tabs, actions));
  }

  const frame = el("div", {
    class: "terminal-frame" + (sessionList.length ? " has-tabs" : ""),
    id: "terminal-frame",
  });

  if (!activeSession) {
    frame.append(
      el(
        "div",
        { class: "terminal-empty-box" },
        el("p", {
          text: projectPanel ? "Run commands using your local account." : "Open a shell, or pick a sign-in or check above.",
        }),
        el("button", {
          class: "btn sm primary",
          type: "button",
          id: "terminal-start-shell-btn",
          disabled: Boolean(launchingPreset),
          text: launchingPreset ? "Starting…" : "Open a new shell",
          on: { click: () => onLaunchPreset && onLaunchPreset("shell") },
        }),
      ),
    );
  } else {
    frame.append(
      el(
        "div",
        { class: "terminal-meta-strip" },
        el(
          "div",
          { class: "terminal-meta-left" },
          mark(statusMarkState(activeSession.status)),
          el("span", { text: statusLabel(activeSession) }),
          activeSession.shell ? chip(activeSession.shell) : null,
          activeSession.cwd
            ? el("span", { class: "terminal-meta-cwd", text: activeSession.cwd })
            : null,
        ),
        el(
          "div",
          { class: "terminal-meta-right" },
          el("span", {
            id: "terminal-size-indicator",
            text: activeSession.cols + "×" + activeSession.rows,
          }),
        ),
      ),
    );

    if (activeSession.error) {
      frame.append(notice("danger", activeSession.error));
    }

    // Surface detected OAuth / sign-in link in a one-click banner!
    const urls =
      activeSession.buffer && Array.isArray(activeSession.buffer.detectedUrls)
        ? activeSession.buffer.detectedUrls
        : [];
    const latestUrl = urls.length ? urls[urls.length - 1] : "";
    if (latestUrl) {
      frame.append(
        el(
          "div",
          { class: "terminal-link-banner", id: "terminal-link-banner" },
          el(
            "div",
            null,
            el("strong", { text: "Detected link: " }),
            el("span", { class: "terminal-link-banner-url", text: latestUrl }),
          ),
          el("a", {
            class: "btn sm primary",
            href: latestUrl,
            text: "Open link in new tab",
            attrs: { target: "_blank", rel: "noopener noreferrer" },
          }),
        ),
      );
    }

    const probe = el("span", {
      class: "terminal-measure-probe",
      text: "MMMMMMMMMM",
      attrs: { "aria-hidden": "true" },
    });
    const screenEl = el("div", {
      class: "terminal-screen",
      id: "terminal-screen",
      attrs: { "data-terminal-session": activeSession.id },
    });
    renderScreenBufferToDom(screenEl, activeSession.buffer, activeSession.status === "connected");

    const screenWrap = el(
      "div",
      {
        class: "terminal-screen-wrap",
        id: "terminal-screen-wrap",
        attrs: {
          tabindex: "0",
          role: "region",
          "aria-label": "Interactive terminal output",
        },
        on: {
          keydown: (ev) => {
            if (!activeSession || activeSession.status !== "connected") return;
            if ((ev.ctrlKey || ev.metaKey) && String(ev.key || "").toLowerCase() === "c") {
              const sel = window.getSelection ? String(window.getSelection() || "") : "";
              if (sel) return; // Allow copying highlighted text
            }
            if ((ev.ctrlKey || ev.metaKey) && String(ev.key || "").toLowerCase() === "v") {
              return; // Let paste event handle clipboard cleanly
            }
            if ((ev.ctrlKey || ev.metaKey) && String(ev.key || "").toLowerCase() === "k") {
              return; // Keep global quick-jump palette shortcut
            }
            const seq = keyEventToTerminalSequence(ev);
            if (!seq) return;
            ev.preventDefault();
            if (onSendInput) onSendInput(activeSession.id, seq);
          },
          paste: (ev) => {
            if (!activeSession || activeSession.status !== "connected") return;
            const pasted = ev.clipboardData ? ev.clipboardData.getData("text") : "";
            if (!pasted) return;
            ev.preventDefault();
            if (onSendInput) onSendInput(activeSession.id, pasted);
          },
        },
      },
      probe,
      screenEl,
    );

    // Mobile / fallback command input row for touch devices and paste workflows
    const mobileInput = el("input", {
      type: "text",
      class: "terminal-mobile-input",
      id: "terminal-mobile-input",
      value: activeSession.watchDraft || "",
      on: { input: (ev) => { activeSession.watchDraft = ev.target.value; } },
      disabled: activeSession.status !== "connected",
      placeholder:
        activeSession.status === "connected"
          ? "Type here or click the terminal screen above…"
          : "Session ended",
      attrs: { autocomplete: "off", spellcheck: "false", "aria-label": "Send line to terminal" },
    });
    const mobileForm = el(
      "form",
      {
        class: "terminal-mobile-input-bar",
        on: {
          submit: (ev) => {
            ev.preventDefault();
            if (!activeSession || activeSession.status !== "connected") return;
            const val = mobileInput.value;
            activeSession.watchDraft = "";
            mobileInput.value = "";
            if (onSendInput) onSendInput(activeSession.id, val + "\r");
          },
        },
      },
      mobileInput,
      el("button", {
        class: "btn sm primary",
        type: "submit",
        disabled: activeSession.status !== "connected",
        text: "Send",
      }),
    );

    frame.append(screenWrap);
    if (activeSession.watchDraft) {
      frame.append(el("small", { class: "hint", text: "Review this command and the working folder before sending." }));
    }
    frame.append(mobileForm);

    // Keep scrolled to bottom and observe resize for live PTY dimensions
    window.requestAnimationFrame(() => {
      screenWrap.scrollTop = screenWrap.scrollHeight;
    });

    if (typeof ResizeObserver === "function" && onResizeSession) {
      let resizeTimer = 0;
      const measureAndResize = () => {
        const probeRect = probe.getBoundingClientRect();
        const wrapRect = screenWrap.getBoundingClientRect();
        if (!probeRect.width || !probeRect.height || !wrapRect.width || !wrapRect.height) return;
        const charW = probeRect.width / 10;
        const charH = probeRect.height;
        const nextCols = Math.max(
          MIN_COLS,
          Math.min(MAX_COLS, Math.floor((wrapRect.width - 32) / charW)),
        );
        const nextRows = Math.max(
          MIN_ROWS,
          Math.min(MAX_ROWS, Math.floor((wrapRect.height - 24) / charH)),
        );
        if (nextCols !== activeSession.cols || nextRows !== activeSession.rows) {
          onResizeSession(activeSession.id, nextCols, nextRows);
        }
      };
      activeResizeObserver = new ResizeObserver(() => {
        if (resizeTimer) window.clearTimeout(resizeTimer);
        resizeTimer = window.setTimeout(measureAndResize, 100);
      });
      activeResizeObserver.observe(screenWrap);
    }
  }

  workspaceWrap.append(frame);
  page.append(workspaceWrap);

  if (
    activeSession &&
    typeof activeSession.preset === "string" &&
    activeSession.preset.includes("login")
  ) {
    page.append(
      el("p", {
        class: "terminal-remote-hint",
        text:
          "Signing in from another computer? Click the detected sign-in link directly, and if the callback uses localhost port 1455, forward it with: ssh -L 1455:127.0.0.1:1455 <host>",
      }),
    );
  }

  root.append(page);
}

export function patchTerminalScreen(session) {
  if (!session || !session.buffer) return false;
  const screenEl = document.getElementById("terminal-screen");
  if (!screenEl || screenEl.getAttribute("data-terminal-session") !== session.id) {
    return false;
  }
  const wrap = document.getElementById("terminal-screen-wrap");
  const atBottom = !wrap || wrap.scrollHeight - wrap.scrollTop - wrap.clientHeight < 40;
  renderScreenBufferToDom(screenEl, session.buffer, session.status === "connected");
  if (wrap && atBottom) {
    wrap.scrollTop = wrap.scrollHeight;
  }
  // If a new URL appeared and no banner is mounted yet, trigger full render so the link banner mounts.
  const urls = Array.isArray(session.buffer.detectedUrls) ? session.buffer.detectedUrls : [];
  if (urls.length && !document.getElementById("terminal-link-banner")) {
    return false;
  }
  const sizeEl = document.getElementById("terminal-size-indicator");
  if (sizeEl) {
    sizeEl.textContent = session.cols + "×" + session.rows;
  }
  return true;
}
