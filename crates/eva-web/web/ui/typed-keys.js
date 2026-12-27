// Keys in a person's own words: "api key …", "the token is …", NAME_KEY=….
// A key without a known form shows itself only by the words around it. The daemon has the same rules
// in typed_keys.rs, and both are held to tests/fixtures/typed-keys.json.

const BEFORE = 64, AFTER = 44;

// Beginnings that say enough without any word beside them, with the fewest characters after them.
const STARTS = [["BSA", 28], ["tvly-", 20], ["pplx-", 32], ["gsk_", 32], ["r8_", 30], ["lin_api_", 30], ["ntn_", 30],
  ["fc-", 28], ["figd_", 30]];

// A space here stands for a space, "-", "_" or nothing.
const CLEAR = [
  "api key", "api token", "api secret", "access key", "access token", "auth token", "secret key", "client secret",
  "private key", "bearer token", "subscription token",
  "api schlüssel", "zugangsschlüssel", "geheimschlüssel", "api nyckel", "api nøkkel", "api nøgle", "api sleutel",
  "clé api", "clé d'api", "clef api", "clave api", "clave de api", "clave de la api", "chave api", "chave de api",
  "chave da api", "chiave api", "api anahtar", "api avain", "klucz api", "api ключ", "ключ api", "api キー",
  "api 密钥", "api 키", "مفتاح api",
];
const VAGUE = [
  "key", "token", "secret", "credential", "schlüssel", "nyckel", "nøkkel", "nøgle", "sleutel", "clé", "clef", "jeton",
  "clave", "chave", "chiave", "anahtar", "avain", "klucz", "ключ", "токен", "キー", "トークン", "密钥", "令牌", "키", "토큰",
  "مفتاح",
];
// "My … key" is a credential, "the key" may be anything.
const MINE = new Set([
  "my", "our", "mein", "meine", "unser", "min", "mitt", "vår", "mijn", "mon", "ma", "mi", "mio", "mia", "meu", "minha",
  "benim", "moj", "mój", "мой", "私の", "我的",
]);
// Words that make "key" or "token" something else.
const OTHER_KEYS = new Set([
  "public", "primary", "foreign", "cache", "partition", "sort", "object", "map", "json", "lookup", "idempotency",
  "session", "translation", "query", "react", "row", "registry", "page", "csrf", "xsrf", "cancel", "cancellation",
  "design", "continuation", "cursor", "host",
]);
// A value right after one of these is named, and it is no key.
const NAMED = new Set([
  "commit", "hash", "sha", "sha1", "sha256", "md5", "id", "ids", "uuid", "guid", "session", "thread", "run", "build",
  "version", "branch", "revision", "rev", "checksum", "digest", "order", "invoice", "ticket", "issue", "file", "folder",
  "path", "bucket", "container", "image", "tag", "user", "project", "model", "pod", "device", "serial", "tracking",
  "address", "fingerprint", "ed25519", "rsa",
]);

// "My key is …" hands a value over as plainly as "my key: …".
const IS = new Set(["is", "ist", "lautet", "är", "er", "es", "est", "è", "é"]);

const isAscii = text => /^[\x00-\x7f]*$/.test(text);
const lower = text => Array.from(text, c => [...c.toLowerCase()][0]).join("");
const words = text => text.match(/[\p{L}\p{N}]+/gu) || [];
const named = text => NAMED.has(words(text).at(-1));

// How often the kind of character changes: small letter, capital, digit.
function turns(part) {
  const kind = c => c >= "0" && c <= "9" ? 0 : c >= "A" && c <= "Z" ? 1 : 2;
  let n = 0;
  for (let i = 1; i < part.length; i++) if (kind(part[i]) !== kind(part[i - 1])) n++;
  return n;
}

// plain: a word, a name, a number, a file, an address. mixed: could still be a name with a number in it.
// hash: a commit, a checksum, a UUID, and the form some services give their keys. random: nobody calls a thing that.
function shape(value) {
  if (!/[A-Za-z]/.test(value) || value.length < 12 || /^[/~]/.test(value)) return "plain";
  // A path has short parts, a key that happens to contain "/" has none.
  if (value.includes("/") && (value.length < 32 || value.split("/").some(part => part.length < 6 || turns(part) < 2))) return "plain";
  // A file, a site or a version.
  const dot = value.lastIndexOf(".");
  if (dot >= 0 && value.length - dot <= 7) return "plain";
  const bare = value.replace(/^0x/, "");
  if (/^[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}$/i.test(value) || (/\d/.test(value) && /^[0-9a-f]{16,}$/i.test(bare))) return "hash";
  let best = "plain";
  for (const part of value.split(/[-_./+~]/)) {
    const digit = /\d/.test(part);
    if ((part.length >= 10 && digit && turns(part) >= 3) || (part.length >= 20 && turns(part) >= 6)) return "random";
    if (part.length >= 8 && digit && turns(part) >= 2) best = "mixed";
  }
  return best;
}

// A value that reads like words, "demo-key-000", and is no file, address or name of a setting.
function couldBeKey(value) {
  const dot = value.lastIndexOf(".");
  return value.length >= 12 && /[A-Za-z]/.test(value) && /\d/.test(value) && !/[/~]/.test(value) &&
    !(value.includes("_") && !/[a-z]/.test(value)) && !(dot >= 0 && value.length - dot <= 7);
}

// How many letters may follow a word: a plural in English, an ending elsewhere. "Tokens" are what a model reads.
function ending(phrase) {
  const word = phrase.split(" ").at(-1);
  if (word === "token") return 0;
  if (["nyckel", "anahtar", "avain", "schlüssel", "sleutel"].includes(word)) return 6;
  return isAscii(word) ? 1 : Infinity;
}

// Where `phrase` starts and ends in `text`, the last one. `camel` is the same text with its capitals.
function last(text, phrase, camel) {
  const allowed = ending(phrase);
  for (let start = text.length - 1; start >= 0; start--) {
    let at = start;
    const fits = [...phrase].every(c => {
      if (c === " ") at += /[ _-]/.test(text[at] || "") ? 1 : 0;
      else if (text[at] === c) at++;
      else return false;
      return true;
    });
    if (!fits) continue;
    const begins = start === 0 || !isAscii(text[start]) || !/[a-z0-9]/i.test(text[start - 1]) ||
      (/[A-Z]/.test(camel[start]) && /[a-z]/.test(camel[start - 1]));
    const more = /^[\p{L}\p{N}]*/u.exec(text.slice(at))[0].length;
    if (begins && (!more || (more <= allowed && (allowed !== 1 || text[at] === "s"))))
      return [start, allowed === Infinity ? at : at + more];
  }
  return null;
}

// What the words say: `clear` when they name an API key or a token, not just "key"; `beside` when nothing but a few
// small words stand between; `handed` when the value stands right behind them: "my key: …", "the API key is …".
function judge(text, camel, before) {
  const latest = phrases => phrases.map(p => last(text, p, camel)).filter(Boolean).reduce((a, b) => a && a[1] > b[1] ? a : b, null);
  const known = latest(CLEAR), vague = latest(VAGUE);
  if (!known && !vague) return null;
  // "api key" also holds "key": the clear one counts when it is the same place.
  const clear = Boolean(known && !(vague && vague[1] > known[1]));
  const [start, end] = clear ? known : vague;
  const earlier = words(text.slice(0, start));
  if (!clear && OTHER_KEYS.has(earlier.at(-1))) return null;
  const gap = before ? text.slice(end) : text.slice(0, start);
  const between = words(gap);
  const beside = between.length <= 3 && between.every(w => [...w].length <= 9 && !/\d/.test(w));
  const joined = /[_-]/.test(text[start - 1] || "");
  const given = before && !between.length && /^[\s"'`]*[=:]/.test(gap) && (joined || !text.slice(start, end).startsWith("key"));
  const mine = earlier.slice(-4).some(w => MINE.has(w)) || text.slice(start, end).endsWith("ım");
  const sure = clear || given || mine;
  const direct = between.length ? between.length === 1 && IS.has(between[0]) : mine || /^[\s"'`]*[=:]/.test(gap);
  return { clear: sure, beside, handed: before && sure && direct };
}

// The words before a value that belong to it: not those of another paragraph or sentence.
function ahead(text, start) {
  const part = text.slice(Math.max(0, start - BEFORE), start);
  for (let i = part.length - 1; i >= 1; i--) {
    const ends = (part[i - 1] === "\n" && part[i] === "\n") || (/[.!?]/.test(part[i - 1]) && /\s/.test(part[i]));
    if (ends && /[\p{L}\p{N}]/u.test(part.slice(i))) return part.slice(i);
  }
  return part;
}

const behind = (text, end) => text.slice(end, end + AFTER).split(/[\n,;]|[.!?](?=\s|$)/)[0];

function isKey(text, start, end) {
  const value = text.slice(start, end);
  if (STARTS.some(([begin, tail]) => value.startsWith(begin) && value.length >= begin.length + tail &&
      turns(value.slice(begin.length)) >= 6)) return true;
  const form = shape(value);
  if (form === "plain" && !couldBeKey(value)) return false;
  const before = ahead(text, start), front = lower(before);
  if (named(front)) return false;
  const after = behind(text, end), back = lower(after);
  const later = judge(back, after, false);
  // "… is my key", not "… changed the key".
  if (later && (words(back)[0] || "ed").endsWith("ed")) later.beside = false;
  return [judge(front, before, true), later].filter(Boolean).some(({ clear, beside, handed }) => form === "random"
    ? value.length >= (clear ? 12 : beside ? 16 : 20)
    : form === "plain" ? handed : clear && beside);
}

// `taken` are the places something else has already dealt with.
export function typedKeys(text, taken = []) {
  const found = [];
  let skip = 0;
  for (const run of text.matchAll(/[A-Za-z0-9_./+~-]+/g)) {
    if (run.index < skip) continue;
    const value = run[0].replace(/[./~-]+$/, "").replace(/^[.+-]+/, "");
    if (!value) continue;
    const start = run.index + run[0].indexOf(value);
    let end = start + value.length;
    // The second half of "id:secret" follows its first half.
    const prior = found.at(-1);
    const second = prior && text[start - 1] === ":" && prior.end === start - 1;
    if (taken.some(([from, to]) => start < to && end > from)) continue;
    if (!isKey(text, start, end) && !(second && shape(value) !== "plain")) continue;
    end += /^={0,2}/.exec(text.slice(end))[0].length;
    skip = end;
    if (second) prior.end = end;
    else found.push({ start, end });
  }
  return found;
}
