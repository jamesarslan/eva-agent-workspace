// The page finds the same keys as the service (typed_keys.rs reads the same table).
const { typedKeys } = await import("/ui/typed-keys.js");
const fill = line => line.replace(/\{(\w+)\}/g, (mark, name) => values[name] || mark);
for (const line of table.keys) {
  const text = fill(line);
  const hidden = typedKeys(text).reverse().reduce((out, k) => out.slice(0, k.start) + "[key]" + out.slice(k.end), text);
  check(hidden === line.replace(/\{\w+\}(:\{\w+\})?/g, "[key]"), line + " became " + hidden);
}
for (const line of table.plain) check(!typedKeys(fill(line)).length, "a normal message lost a word: " + line);

// Sent at once after typing: the message waits for the vault of Eva, not for the person.
location.hash = "#/chat";
await wait(() => q('#one-list [data-chat-title="Morning check-in"] .chat-thread-item'), "chat");
q('#one-list [data-chat-title="Morning check-in"] .chat-thread-item').click();
await wait(() => q(".chat-thread .chat-msg") && q("#chat-send-btn"), "its messages");
type(q("#chat-input"), "add brave mcp with api key " + values.brave);
q("#chat-send-btn").click();
const sent = await wait(() => calls.find(c => /chat\/(routed\/)?stream$/.test(c.path)), "the message");
const text = JSON.parse(sent.raw).message;
check(text.startsWith("add brave mcp with api key $$") && lockShape.test(text), "sent: " + text.slice(0, 60));
const vault = "/api/local/secrets/obfuscate";
check(calls.every(c => c.path === vault || !c.raw.includes(values.brave)), "the key left the page");
check(calls.filter(c => c.path === vault).every(c => JSON.parse(c.raw).text === values.brave), "more than the key went to the vault");
const mark = await wait(() => q(".chat-msg.is-user .hidden-key"), "the mark in the message");
check(mark.textContent === "Key hidden" && !q(".chat-thread").textContent.includes(":L$$"), "the lock shows");
check(!JSON.stringify([{ ...localStorage }, { ...sessionStorage }]).includes(values.brave), "the key is in the browser store");
