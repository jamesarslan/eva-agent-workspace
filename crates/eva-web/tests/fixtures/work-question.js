// OMP ask without an explicit message repeats every question's label in text.
// Exercise native controls and intercept every decision in this test page.
const endpoint = "/api/local/work-sessions/ws_demo1";
const preview = window.fetch;
const answers = [];
const width = { name: "width", label: "Which width?", kind: "radio", options: ["Narrow", "Wide"], required: true };
const extra = { name: "extras", label: "Which checks?", kind: "checkbox", options: ["Zoom", "Touch"] };
const name = { name: "notes", label: "Notes", kind: "text" };
const questions = [
  { request_id: "one", method: "ask", text: width.label, fields: [width] },
  { request_id: "typed", method: "ask", title: " Notes ", text: "Notes", fields: [name] },
  { request_id: "several", method: "ask", text: "Which width?\nWhich checks?\nNotes", fields: [width, extra, name] },
  { request_id: "named", method: "ask", title: "Check gallery", text: "Which width?\nWhich checks?", fields: [width, extra] },
  { request_id: "detail", method: "form", title: "Gallery", text: "Which width? Choose the smallest supported view.",
    fields: [width, name] },
  { request_id: "plain", method: "input", text: "Which folder?" },
  { request_id: "hidden", method: "select", text: "Go on?", options: ["Keep\u202e it", "Family \ud83d\udc69\u200d\ud83d\udd27 \u0645\u06cc\u200c\u062e e\u0301"] },
];
window.fetch = async (target, options = {}) => {
  const url = new URL(target, location.href);
  if (url.origin !== location.origin) throw new Error("external request");
  if (options.method && options.method !== "GET") {
    if (url.pathname !== endpoint + "/answer") throw new Error("unexpected write");
    answers.push(JSON.parse(options.body));
    return Response.json({ ok: true });
  }
  const response = await preview(target, options);
  if (url.pathname !== endpoint) return response;
  const detail = await response.json();
  return Response.json({ ...detail, pending_approvals: [], pending_questions: questions });
};
location.hash = "#/work/s/ws_demo1";
const card = id => document.querySelector('.work-question-card[data-question-id="' + id + '"]');
const check = (v, msg) => { if (!v) issues.push(msg); };
const once = (id, label) => check(card(id).textContent.split(label).length === 2, id + " must show " + label + " once");
await waitForState(() => card("plain"), "Work questions");
for (const q of questions) {
  const c = card(q.request_id);
  const title = document.getElementById(c.getAttribute("aria-labelledby"));
  check(title && c.contains(title) && title.textContent.trim(), "missing section name " + q.request_id);
  check(c.scrollWidth <= c.clientWidth + 1, "question overflow " + q.request_id);
}
once("one", width.label);
once("typed", name.label);
once("named", "Check gallery");
once("named", extra.label);
for (const f of [width, extra, name]) once("several", f.label);
check(card("detail").textContent.includes(questions[4].text) && card("detail").textContent.includes("Gallery") &&
  card("detail").querySelector("legend").textContent.includes(width.label), "removed distinct details");
check(card("several").querySelectorAll("fieldset legend").length === 2, "lost group labels");
const choices = card("hidden").querySelectorAll("[data-question-option]");
check(choices[0].textContent === "Keep<U+202E> it" && choices[1].textContent === questions[6].options[1], "a sign of a choice is hidden: " + choices[0].textContent + choices[1].textContent);
const typed = card("typed").querySelector("input");
check(typed.labels.length === 1 && typed.labels[0].textContent === name.label, "lost input label");
const one = card("one");
const radios = one.querySelectorAll("input[type=radio]");
check(radios.length === 2 && radios[0].labels[0].textContent === "Narrow" && radios[1].labels[0].textContent === "Wide" &&
  one.querySelector("fieldset[aria-required=true] legend").textContent.includes("Which width? Required"), "lost required group");
one.querySelector("form").requestSubmit();
check(!answers.length && document.activeElement === radios[0] && radios[0].getAttribute("aria-invalid") === "true" &&
  one.querySelector("[role=alert]").textContent.includes(width.label), "missing required check or focus");
radios[1].labels[0].click();
one.querySelector("form").requestSubmit();
await waitForState(() => !card("one"), "radio answer");
check(answers[0].request_id === "one" && answers[0].data.width === "Wide", "changed radio answer or request");
const box = card("plain").querySelector("textarea");
box.value = "Demo folder";
box.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", cancelable: true }));
await waitForState(() => !card("plain"), "keyboard answer");
check(answers.length === 2 && answers[1].request_id === "plain" && answers[1].answer === "Demo folder", "changed Enter answer");
choices[0].click();
await waitForState(() => !card("hidden"), "answer with a hidden sign");
check(answers[2].answer === questions[6].options[0], "the answer is what the agent asked");
