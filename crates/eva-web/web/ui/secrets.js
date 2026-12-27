// Ephemeral pasted-secret guard & reversible lock-placeholder handling (OMP-style).
// Keep the draft mapping in memory only. A trusted Eva host may register
// pasted values in its own volatile vault. The prompt contains `$$<KIND>_<HEX8>:L$$` placeholders.

import { currentSessionRevision, fetchSecretsConfig, obfuscatePastedSecrets } from "./api.js";
import { clear, el } from "./dom.js";
import { typedKeys } from "./typed-keys.js";

let cachedSecretsConfig = {
  mode: "auto",
  restore_in_tools: true,
  vaulted_count: 0,
  loaded: false,
};

const sessionSecrets = new Map();
let guardRead = null;
const LOCK = /^\$\$[A-Z0-9_]+_[A-F0-9]{8}:L\$\$$/;

export function clearDraftSecrets() {
  guardRead = null;
  sessionSecrets.clear();
  cachedSecretsConfig.vaulted_count = 0;
  cachedSecretsConfig.loaded = false;
  cachedSecretsConfig.mode = "auto";
}

// Locks are made in this page first. Only a value the host holds can be used after sending, for a command or by the card
// that connects an app. This gives it the values themselves, never the draft around them, and returns the text with its
// locks. Nothing to do: null, so that a normal message is sent without waiting.
export function keepDraftSecrets(text) {
  const own = [...sessionSecrets.values()].filter(entry => !entry.kept && text.includes(entry.placeholder));
  if (!own.length || !trustedHost() || typeof fetch !== "function") return null;
  return Promise.all(own.map(async entry => {
    const kept = entry.host || (await obfuscatePastedSecrets({ text: entry.raw, whole: entry.kind }).catch(() => null))
      ?.detections?.[0]?.placeholder;
    if (!LOCK.test(kept || "") || !sessionSecrets.has(entry.placeholder)) return null;
    entry.host = kept;
    sessionSecrets.set(kept, { ...entry, placeholder: kept, kept: true });
    return [entry.placeholder, kept];
  })).then(swaps => swaps.filter(Boolean).reduce((out, [from, to]) => out.split(from).join(to), text));
}

function trustedHost() {
  const { hostname, protocol } = globalThis.location || {};
  return protocol === "https:" || (protocol === "http:" && ["127.0.0.1", "localhost", "[::1]", "::1"].includes(hostname));
}

export function protectedDraftText(text) {
  return getCachedSecretsMode() === "off" ? text : obfuscateDraftSecrets(text).text;
}

export function getCachedSecretsConfig() {
  return cachedSecretsConfig;
}

export function getCachedSecretsMode() {
  return cachedSecretsConfig.mode || "auto";
}

export function setCachedSecretsConfig(next) {
  if (!next || typeof next !== "object") return cachedSecretsConfig;
  guardRead = null;
  cachedSecretsConfig = {
    mode: ["auto", "on", "off"].includes(String(next.mode || "").toLowerCase())
      ? String(next.mode).toLowerCase()
      : "auto",
    restore_in_tools: next.restore_in_tools !== false,
    vaulted_count: Number(next.vaulted_count || 0),
    loaded: true,
  };
  return cachedSecretsConfig;
}

export async function loadSecretsConfig() {
  if (typeof fetch !== "function") return cachedSecretsConfig;
  const revision = currentSessionRevision();
  if (guardRead?.revision === revision) return guardRead.pending;
  // A composer can mount several times as its agent and accounts arrive.
  const read = { revision };
  guardRead = read;
  read.pending = fetchSecretsConfig().then(cfg => {
    if (cfg && guardRead === read && revision === currentSessionRevision()) setCachedSecretsConfig(cfg);
    return cachedSecretsConfig;
  }).catch(() => cachedSecretsConfig).finally(() => {
    if (guardRead === read) guardRead = null;
  });
  await read.pending;
  return cachedSecretsConfig;
}

function draftLock(kind, raw) {
  for (const entry of sessionSecrets.values()) {
    if (entry.raw === raw && entry.kind === kind) return entry.host || entry.placeholder;
  }
  if (!globalThis.crypto?.getRandomValues) return "";
  let placeholder = "";
  do {
    const id = globalThis.crypto.getRandomValues(new Uint32Array(1))[0];
    placeholder = "$$" + kind + "_" + id.toString(16).toUpperCase().padStart(8, "0") + ":L$$";
  } while (sessionSecrets.has(placeholder));
  return placeholder;
}

function isBoundaryBefore(text, idx) {
  if (idx <= 0) return true;
  return !/[A-Za-z0-9_-]/.test(text[idx - 1]);
}

function isPlaceholderVal(val) {
  const s = String(val || "").trim();
  if (!s) return true;
  if (
    /^\$\$[A-Z0-9_]+_[A-F0-9]{8}:L\$\$/i.test(s) ||
    s.startsWith("${") ||
    s.startsWith("<") ||
    s.startsWith("[REDACTED") ||
    /^[*.•]+$/.test(s) ||
    /^\$[A-Za-z0-9_]+$/.test(s) ||
    /^\{[A-Za-z0-9_]*\}*$/.test(s)
  ) {
    return true;
  }
  return ["redacted", "changeme", "example", "placeholder", "none", "null", "false", "true"].includes(
    s.toLowerCase(),
  );
}

function findLockRanges(text) {
  const ranges = [];
  const rx = /\$\$[A-Z0-9_]+_[A-F0-9]{8}:L\$\$/gi;
  let m;
  while ((m = rx.exec(text)) !== null) {
    ranges.push([m.index, m.index + m[0].length]);
  }
  return ranges;
}

function overlapsRange(start, end, ranges) {
  return ranges.some(([rs, re]) => start >= rs && end <= re);
}

const PREFIX_PATTERNS = [
  { rx: /-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----[\s\S]*?(?:-----END [A-Z0-9 ]*PRIVATE KEY-----|$)/g, kind: "PRIVATE_KEY", label: "Private key block", boundary: false },
  { rx: /\bBearer\s+eyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{4,}\.[A-Za-z0-9_-]{4,}/g, kind: "JWT", label: "JWT Bearer token", boundary: false },
  { rx: /\beyJhbGciOi[A-Za-z0-9_-]{6,}\.[A-Za-z0-9_-]{4,}\.[A-Za-z0-9_-]{4,}/g, kind: "JWT", label: "JWT token", boundary: false },
  { rx: /xai-[A-Za-z0-9_-]{20,}/g, kind: "XAI_KEY", label: "xAI API key", boundary: true },
  { rx: /sk-or-v1-[A-Za-z0-9_-]{8,}/g, kind: "OPENROUTER_KEY", label: "OpenRouter API key", boundary: true },
  { rx: /sk-ant-[A-Za-z0-9_-]{8,}/g, kind: "ANTHROPIC_KEY", label: "Anthropic API key", boundary: true },
  { rx: /sk-proj-[A-Za-z0-9_-]{10,}/g, kind: "OPENAI_KEY", label: "OpenAI API key", boundary: true },
  { rx: /sk-svcacct-[A-Za-z0-9_-]{10,}/g, kind: "OPENAI_KEY", label: "OpenAI service key", boundary: true },
  { rx: /sk-(?:live|test)[A-Za-z0-9_-]{10,}/g, kind: "API_KEY", label: "API secret key", boundary: true },
  { rx: /sk-[A-Za-z0-9_-]{16,}/g, kind: "API_KEY", label: "API secret key (sk-)", boundary: true },
  { rx: /AIza[0-9A-Za-z_-]{20,}/g, kind: "GOOGLE_KEY", label: "Google / Vertex API key", boundary: true },
  { rx: /ya29\.[0-9A-Za-z._-]{20,}/g, kind: "GOOGLE_OAUTH", label: "Google OAuth token", boundary: true },
  { rx: /github_pat_[A-Za-z0-9_]{8,}/g, kind: "GITHUB_TOKEN", label: "GitHub PAT", boundary: true },
  { rx: /gh[pousr]_[A-Za-z0-9_]{12,}/g, kind: "GITHUB_TOKEN", label: "GitHub token", boundary: true },
  { rx: /ghp_[A-Za-z0-9_]{6,}/g, kind: "GITHUB_TOKEN", label: "GitHub token", boundary: true },
  { rx: /glpat-[A-Za-z0-9_-]{16,}/g, kind: "GITLAB_TOKEN", label: "GitLab PAT", boundary: true },
  { rx: /hf_[A-Za-z0-9]{16,}/g, kind: "HF_TOKEN", label: "Hugging Face token", boundary: true },
  { rx: /xox[bp]-[0-9A-Za-z-]{3,}/g, kind: "SLACK_TOKEN", label: "Slack token", boundary: true },
  { rx: /xox[ars]-[0-9A-Za-z-]{8,}/g, kind: "SLACK_TOKEN", label: "Slack token", boundary: true },
  { rx: /(?:sk|rk)_(?:live|test)_[A-Za-z0-9]{16,}/g, kind: "STRIPE_KEY", label: "Stripe API key", boundary: true },
  { rx: /whsec_[A-Za-z0-9]{16,}/g, kind: "STRIPE_WEBHOOK", label: "Stripe webhook secret", boundary: true },
  { rx: /npm_[A-Za-z0-9]{20,}/g, kind: "NPM_TOKEN", label: "npm access token", boundary: true },
  { rx: /SG\.[A-Za-z0-9_-]{12,}\.[A-Za-z0-9_-]{12,}/g, kind: "SENDGRID_KEY", label: "SendGrid API key", boundary: true },
  { rx: /(?:AKIA|ASIA)[0-9A-Z]{16}/g, kind: "AWS_KEY", label: "AWS access key", boundary: true },
  { rx: /(?:bot)?[0-9]{5,16}:A[A-Za-z0-9_-]{30,}/g, kind: "TELEGRAM_TOKEN", label: "Telegram bot token", boundary: true },
];

export function detectSecrets(text) {
  const str = String(text || "");
  if (!str) return [];
  const lockRanges = findLockRanges(str);
  const found = [];

  for (const rule of PREFIX_PATTERNS) {
    rule.rx.lastIndex = 0;
    let m;
    while ((m = rule.rx.exec(str)) !== null) {
      if (rule.boundary && !isBoundaryBefore(str, m.index)) continue;
      found.push({
        start: m.index,
        end: m.index + m[0].length,
        kind: rule.kind,
        label: rule.label,
        raw: m[0],
      });
    }
  }

  const bearer = /\bBearer[ \t]+([A-Za-z0-9+._/-]{12,})/gi;
  let match;
  while ((match = bearer.exec(str)) !== null) {
    const raw = match[1];
    if (isPlaceholderVal(raw)) continue;
    found.push({ start: bearer.lastIndex - raw.length, end: bearer.lastIndex, kind: "BEARER_TOKEN", label: "Bearer token", raw });
  }

  // Embedded URL password: scheme://user:password@host
  const urlRx = /:\/\/[^\s/\\:@]+:([^@\s/\\]+)@/g;
  let um;
  while ((um = urlRx.exec(str)) !== null) {
    const pass = um[1] || "";
    if (pass.length >= 8 && !isPlaceholderVal(pass)) {
      const pStart = um.index + um[0].indexOf(":" + pass + "@") + 1;
      found.push({
        start: pStart,
        end: pStart + pass.length,
        kind: "URL_SECRET",
        label: "URL password",
        raw: pass,
      });
    }
  }

  // Inline key=value credentials
  const kvRx = /(password|passwd|api_key|secret_key|access_token|auth_token|client_secret)["']?[ \t]*([=:])[ \t]*(?:[\r\n][ \t\r\n]*(?=["']))?(?:"((?:\\.|[^"\\\r\n])+)"|'((?:\\.|[^'\\\r\n])+)'|([^\s,;'"\r\n]+))/gi;
  let km;
  while ((km = kvRx.exec(str)) !== null) {
    const keyName = (km[1] || "").toLowerCase();
    const rawVal = km[3] ?? km[4] ?? km[5] ?? "";
    const minLen = keyName.startsWith("pass") ? 1 : 8;
    if (rawVal.length >= minLen && !isPlaceholderVal(rawVal)) {
      const valIdx = km.index + km[0].lastIndexOf(rawVal);
      found.push({
        start: valIdx,
        end: valIdx + rawVal.length,
        kind: "INLINE_SECRET",
        label: "Inline credential (" + keyName + ")",
        raw: rawVal,
      });
    }
  }

  const filtered = found
    .filter((s) => !overlapsRange(s.start, s.end, lockRanges))
    .sort((a, b) => a.start - b.start || b.end - a.end);

  const merged = [];
  for (const item of filtered) {
    if (merged.length && item.start < merged[merged.length - 1].end) continue;
    merged.push(item);
  }
  return merged;
}

// Everything in a person's own message that is a secret: the known forms, and values that only the words beside them
// give away. Names, paths and notes are checked for the known forms alone.
export function detectTypedSecrets(text) {
  const str = String(text || ""), sure = detectSecrets(str);
  const taken = [...sure.map(({ start, end }) => [start, end]), ...findLockRanges(str)];
  return [...sure, ...typedKeys(str, taken).map(({ start, end }) =>
    ({ start, end, kind: "API_KEY", label: "Key", raw: str.slice(start, end) }))].sort((a, b) => a.start - b.start);
}

export function obfuscateDraftSecrets(text) {
  const str = String(text || "");
  const spans = detectTypedSecrets(str);
  if (!spans.length) return { text: str, detections: [] };

  let out = "";
  let cursor = 0;
  const detections = [];
  for (const sp of spans) {
    out += str.slice(cursor, sp.start);
    const placeholder = draftLock(sp.kind, sp.raw);
    if (!placeholder) {
      out += "[REDACTED]";
      cursor = sp.end;
      continue;
    }
    if (sessionSecrets.size >= 256 && !sessionSecrets.has(placeholder)) {
      sessionSecrets.delete(sessionSecrets.keys().next().value);
    }
    if (!sessionSecrets.has(placeholder)) sessionSecrets.set(placeholder, { placeholder, kind: sp.kind, label: sp.label, raw: sp.raw });
    out += placeholder;
    detections.push({ placeholder, kind: sp.kind, label: sp.label, raw: sp.raw });
    cursor = sp.end;
  }
  out += str.slice(cursor);
  return { text: out, detections };
}

export function renderSecretBar(barEl, inputEl, onValueChange) {
  if (!barEl || !inputEl) return;
  clear(barEl);
  const val = String(inputEl.value || "");
  const active = [];
  for (const [ph, entry] of sessionSecrets.entries()) {
    if (val.includes(ph)) active.push(entry);
  }
  if (!active.length) {
    barEl.hidden = true;
    return;
  }
  barEl.hidden = false;
  for (const item of active) {
    barEl.append(
      el(
        "div",
        { class: "secret-paste-chip" },
        el("span", { class: "secret-paste-tag", text: "Protected" }),
        el("span", { class: "secret-paste-label", text: item.label + " hidden as " }),
        el("code", { class: "secret-paste-code", text: item.placeholder }),
        el(
          "span",
          { class: "secret-paste-actions" },
          el("button", {
            type: "button",
            class: "btn sm quiet",
            text: "Reveal in draft",
            on: {
              click: () => {
                const cur = String(inputEl.value || "");
                const next = cur.split(item.placeholder).join(item.raw);
                inputEl.value = next;
                sessionSecrets.delete(item.placeholder);
                if (onValueChange) onValueChange(next);
                renderSecretBar(barEl, inputEl, onValueChange);
                inputEl.focus();
              },
            },
          }),
          el("button", {
            type: "button",
            class: "btn sm quiet",
            text: "Remove",
            on: {
              click: () => {
                const cur = String(inputEl.value || "");
                const next = cur.split(item.placeholder).join("");
                inputEl.value = next;
                sessionSecrets.delete(item.placeholder);
                if (onValueChange) onValueChange(next);
                renderSecretBar(barEl, inputEl, onValueChange);
                inputEl.focus();
              },
            },
          }),
        ),
      ),
    );
  }
  barEl.append(credentialSettingsLinks());
}

export function credentialSettingsLinks() {
  return el("span", { class: "hint" }, "Connect accounts in ",
    el("a", { class: "link", href: "#/models", text: "Models" }), " or ",
    el("a", { class: "link", href: "#/plugins", text: "Plugins" }), ".");
}

// A name or a preview has no use for a lock.
export function withoutLocks(text) {
  return String(text || "").replace(/\$\$[A-Z0-9_]+_[A-F0-9]{8}:L\$\$/g, "(hidden key)");
}

// A message with a mark in the place of each lock. `render` turns the text between them into nodes.
export function withHiddenKeys(text, render = part => [part]) {
  return String(text || "").split(/(\$\$[A-Z0-9_]+_[A-F0-9]{8}:L\$\$)/).flatMap(part => !part ? [] : LOCK.test(part)
    ? [el("span", { class: "hidden-key", title: "Eva hid this key. The model got a placeholder in its place.", text: "Key hidden" })]
    : render(part));
}

// Durable fields, including commands and approval notes, cannot use
// restorable draft locks. Check typed text again before submission.
export function guardSavedText(...inputs) {
  const warning = el("p", { class: "field-error", hidden: true, attrs: { role: "alert" } },
    "Remove secrets and protected placeholders. ", credentialSettingsLinks());
  const warn = () => { warning.hidden = false; };
  for (const inputEl of inputs) {
    attachPastedSecretGuard({ inputEl, onWarn: warn });
    inputEl.addEventListener("input", () => { warning.hidden = true; });
  }
  return { warning, valid() {
    const unsafe = inputs.find(field => field.value.includes(":L$$") || detectSecrets(field.value).length);
    if (!unsafe) return true;
    warn();
    unsafe.focus();
    return false;
  } };
}

/**
 * Attach OMP-style pasted-secret protection to a composer `<textarea>` or `<input>`.
 * When `onWarn` is passed (for non-secret stores like Memory), refuses/warns without vaulting.
 */
export function attachPastedSecretGuard({
  inputEl,
  barEl = null,
  getMode = getCachedSecretsMode,
  onValueChange = null,
  onWarn = null,
} = {}) {
  if (!inputEl || typeof inputEl.addEventListener !== "function") return;
  if (!onWarn && !cachedSecretsConfig.loaded && typeof fetch === "function") {
    loadSecretsConfig();
  }
  if (barEl) renderSecretBar(barEl, inputEl, onValueChange);

  // Some keyboards and drag-and-drop only produce an input event. Run
  // before the draft handlers and never register the whole field on a host.
  const enabled = () => onWarn || typeof getMode !== "function" || getMode() !== "off";
  let prior = onWarn ? inputEl.value : "";
  inputEl.addEventListener("input", (ev) => {
    const bulk = /^(insertFromPaste|insertFromDrop|insertReplacementText|insertFromYank)/.test(ev.inputType) ||
      (!ev.isComposing && (!ev.inputType || (ev.inputType === "insertText" && (ev.data == null || ev.data.length > 1))));
    if (bulk && enabled()) {
      if (onWarn && (inputEl.value.includes(":L$$") || detectSecrets(inputEl.value).length)) {
        inputEl.value = prior;
        ev.stopImmediatePropagation();
        onWarn("Remove secrets and protected placeholders before saving a note.");
        return;
      }
      if (!onWarn) {
        const { text } = obfuscateDraftSecrets(inputEl.value);
        if (text !== inputEl.value) inputEl.value = text;
      }
    }
    if (onWarn) prior = inputEl.value;
    if (barEl) renderSecretBar(barEl, inputEl, onValueChange);
  }, true);

  inputEl.addEventListener("paste", (ev) => {
    if (!enabled()) return;
    const rawClip =
      (ev && ev.clipboardData && typeof ev.clipboardData.getData === "function"
        ? ev.clipboardData.getData("text/plain") || ev.clipboardData.getData("text")
        : "") || "";
    if (!rawClip) return;

    // A user can type the label and paste only its value. Inspect the
    // prospective field as well as a standalone token in the clipboard.
    const curVal = String(inputEl.value || "");
    const selStart = typeof inputEl.selectionStart === "number" ? inputEl.selectionStart : curVal.length;
    const selEnd = typeof inputEl.selectionEnd === "number" ? inputEl.selectionEnd : curVal.length;
    const before = curVal.slice(0, selStart);
    const after = curVal.slice(selEnd);
    const candidate = before + rawClip + after;
    const detect = onWarn ? detectSecrets : detectTypedSecrets;
    const contextual = detect(candidate).some((sp) => sp.start < selStart + rawClip.length && sp.end > selStart);
    const scan = contextual ? candidate : rawClip;
    const standalone = detect(rawClip).length > 0;
    if (!contextual && !standalone && !(onWarn && rawClip.includes(":L$$"))) return;
    ev.preventDefault();
    if (onWarn) {
      onWarn("Remove secrets and protected placeholders before saving a note.");
      return;
    }

    const { text: obfText } = obfuscateDraftSecrets(scan);
    const nextVal = contextual ? obfText : before + obfText + after;
    inputEl.value = nextVal;
    const nextCursor = nextVal.endsWith(after) ? nextVal.length - after.length : nextVal.length;
    if (typeof inputEl.setSelectionRange === "function") {
      try {
        inputEl.setSelectionRange(nextCursor, nextCursor);
      } catch (_err) {
        // Ignore selection errors.
      }
    }
    if (onValueChange) onValueChange(nextVal);
    if (barEl) renderSecretBar(barEl, inputEl, onValueChange);

    const drafted = inputEl.value;
    keepDraftSecrets(drafted)?.then(kept => {
      // The person may have typed on, or gone to another page, while the host answered.
      if (kept === drafted || inputEl.isConnected === false) return;
      if (inputEl.value === drafted) {
        const cursor = inputEl.selectionStart + kept.length - drafted.length;
        inputEl.value = kept;
        if (onValueChange) onValueChange(kept);
        if (globalThis.document?.activeElement === inputEl) inputEl.setSelectionRange(cursor, cursor);
      }
      if (barEl) renderSecretBar(barEl, inputEl, onValueChange);
    });
  });
}
