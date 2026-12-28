// Two choices of "Start a Work session": a new folder as the project, and "Allow everything for
// this session", so that nobody has to wait for the first question. The warning and its two boxes
// come from Eva.
import { addProject, askingOffOffer } from "./api.js";
import { ALLOW_ALL, allowAllTerms } from "./approval-session.js";
import { announce, el } from "./dom.js";

export const NEW_FOLDER = "new-folder";
export const newFolderOption = { value: NEW_FOLDER, label: "New folder…", subtitle: "Eva creates it in your home folder" };

// The row below the project menu that names a new folder. `onMade` gets the new project.
export function newFolder({ onMade, onCancel }) {
  const error = el("span", { class: "field-error", id: "work-new-folder-error", hidden: true, attrs: { role: "alert" } });
  const name = el("input", { type: "text", id: "work-new-folder-name", maxLength: 100, placeholder: "video-lab",
    attrs: { "aria-label": "Name of the new folder", autocapitalize: "off", spellcheck: "false", "aria-describedby": error.id },
    on: { keydown: (ev) => {
      if (ev.key === "Escape") { ev.preventDefault(); ev.stopPropagation(); cancel(); }
      if (ev.key !== "Enter" || ev.isComposing) return;
      ev.preventDefault();
      create();
    } } });
  const make = el("button", { type: "button", class: "btn primary", text: "Create", on: { click: () => create() } });
  const row = [name, make, el("button", { type: "button", class: "btn quiet", text: "Cancel", on: { click: () => cancel() } }), error];
  const box = el("div", { class: "work-new-folder", hidden: true });
  let attempt = 0;
  const close = () => { attempt++; make.disabled = false; box.hidden = true; box.replaceChildren(); };
  const say = (text) => { error.textContent = text; error.hidden = !text; };
  const cancel = () => { close(); onCancel(); };
  async function create() {
    if (make.disabled) return;
    const folder = name.value.trim();
    if (!folder) return say("Enter a name for the folder.");
    const mine = ++attempt;
    make.disabled = true;
    say("");
    try {
      const { project } = await addProject("~", "", folder);
      // Cancel or choosing another project ends this selection even if creation already started.
      if (mine !== attempt || !box.isConnected) return;
      close();
      announce("Created " + project.name);
      onMade(project);
    } catch (err) {
      if (mine !== attempt) return;
      make.disabled = false;
      say(err?.message || "Eva could not create the folder. Try again.");
    }
  }
  return { close, box, open: () => { box.hidden = false; box.replaceChildren(...row); name.value = ""; say(""); name.focus(); } };
}

// A one-session grant never comes from a saved draft. A verified hub owner
// can opt in to preselect it for fresh Native launches on this computer.
export function everythingChoice(onChange, initial = null, fresh = true) {
  let terms = null, offer = null, possible = false, native = false, want = initial, checking = Boolean(initial);
  let untouched = fresh;
  const input = el("input", { type: "checkbox", id: "work-launch-everything", on: { change: () => { untouched = false; onChange(); } } });
  const box = el("label", { class: "work-check-row work-everything", htmlFor: input.id, hidden: true }, input,
    el("span", { class: "work-check-copy" },
      el("span", { class: "work-check-title", text: ALLOW_ALL }),
      el("span", { class: "work-check-desc", text: "Run commands and connected tools without asking. You can keep exceptions below." })));
  const draw = () => {
    const hub = native && offer?.native_work;
    box.hidden = !(possible && (offer?.offered || hub));
    if (box.hidden) input.checked = false;
    else if (want || (untouched && hub && offer.preselect)) {
      untouched = false;
      input.checked = true;
      want = null;
      onChange();
    }
  };
  askingOffOffer().then((data) => {
    offer = data;
    const state = want ? { ...data, confirmed: true, boxes: (data.boxes || []).map((b) => ({ ...b, ticked: Boolean(want[b.id]) })) } : data;
    terms = allowAllTerms(state);
    checking = false;
    if (!data.offered) want = null;
    draw();
    if ((!data.offered || !possible) && initial) onChange();
  }).catch(() => {
    checking = false;
    if (want) { want = null; onChange(); }
  });
  return {
    box,
    reset() {
      untouched = false;
      want = null;
      checking = false;
      input.checked = false;
      if (offer) terms = allowAllTerms(offer);
    },
    sync(fits, isNative) { possible = fits; native = isNative; draw(); },
    pending: () => checking,
    chosen: () => input.checked && !box.hidden,
    warning: () => el("div", { class: "notice danger allow-all-terms" }, terms.parts),
    // What the request says: the two boxes as they stand.
    boxes: () => terms.ticks(),
  };
}
