// An app that refused its key: what the step says, and the card under the answer that changes the key.
import { announce, el } from "./dom.js";
import { request } from "./api.js";
import { signInBox } from "./plugin-connect.js";
import { action, failure, field, loading, note, row, stack, sub } from "./studio.js";

/** Whether the line of a step says this. It is the whole reason, so nothing else has to say "Failed". */
export const saysRefused = text => / (refused the key|did not allow this)$/.test(String(text || "").trim());

export function keyCard({ data }) {
  const text = data.said;
  const path = "/api/local/plugins/" + encodeURIComponent(data.account) + "/key";
  const card = el("section", { class: "studio connect-card", attrs: { "data-key-card": data.account, "aria-label": data.app } });
  const status = stack();
  const saved = () => {
    card.replaceChildren(el("strong", { text: data.app }), sub("The new key is saved. Send your request again to use it."));
    announce("The new key is saved.");
  };
  function closed(problem = "") {
    card.replaceChildren(el("strong", { text }), problem ? note(problem, "error") : "", row(action("Change the key", open, "primary")));
  }
  async function open() {
    card.replaceChildren(el("strong", { text }), loading("Opening…"));
    try {
      const asks = await request(path);
      if (asks.signed_in) return card.replaceChildren(el("strong", { text }), signInBox({ account: data.account }, { done: saved, stopped: closed }));
      form(asks);
    } catch (e) { closed(failure(e)); }
  }
  function form({ label, fields, docs_url: help }) {
    const boxes = fields.map(f => ({ ...f, box: el("input", {
      class: "studio-input", type: "password", autocomplete: "new-password", spellcheck: false, attrs: { "data-new-key": f.slot },
    }) }));
    const save = action("Save", async () => {
      const secrets = Object.fromEntries(boxes.map(f => [f.slot, f.box.value.trim()]).filter(([, value]) => value));
      if (!Object.keys(secrets).length) return boxes[0]?.box.focus();
      save.disabled = true;
      status.replaceChildren(loading("Asking " + label + "…"));
      try {
        const done = await request(path, { method: "POST", body: { secrets } });
        if (done.ok) return saved();
        status.replaceChildren(note(done.problem, "error"));
      } catch (e) { status.replaceChildren(note(failure(e), "error")); }
      save.disabled = false;
    }, "primary");
    status.replaceChildren();
    card.replaceChildren(el("strong", { text: "New key for " + label }),
      ...boxes.map(f => field(f.label + (f.required || boxes.length === 1 ? "" : " (optional)"), f.box, [f.help, "Saved in Eva’s key store. Who may use the app stays as it is."].filter(Boolean).join(" "))),
      status, row(save, action("Cancel", () => closed(), "quiet"),
        help && el("a", { class: "studio-action quiet", href: help, target: "_blank", rel: "noreferrer", text: "Help from the maker" })));
    // The message box floats over the end of the page and would hide "Save".
    boxes[0]?.box.focus({ preventScroll: true });
    card.scrollIntoView({ block: "center" });
  }
  closed();
  return card;
}
