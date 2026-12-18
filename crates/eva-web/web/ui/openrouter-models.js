// Navigate no links and send no search strings. Only the owner-initiated list
// request goes to the daemon, which uses a fixed public endpoint.
import { el, clear } from "./dom.js";
import { fetchOpenRouterModels } from "./api.js";

const modelId = /^(?!sk-)[a-z0-9][a-z0-9_.:-]*(?:\/[a-z0-9][a-z0-9_.:-]*)*$/i;
const valid = id => typeof id === "string" && id.length <= 192 && modelId.test(id);
const page = /^https:\/\/openrouter\.ai\/([a-z0-9_.:-]+\/[a-z0-9_.:-]+)\/?(?:\?reasoningEffort=(auto|low|medium|high|xhigh|max))?$/i;

function description(row) {
  const hints = [row.tools ? "Tools" : "No tools listed"];
  if (row.reasoning) hints.push("Reasoning");
  if (row.context) hints.push(new Intl.NumberFormat(undefined, { notation: "compact" }).format(row.context) + " context");
  const input = row.input_per_million;
  const output = row.output_per_million;
  if (Number.isFinite(input) && Number.isFinite(output)) {
    const format = new Intl.NumberFormat("en-US", { style: "currency", currency: "USD", maximumFractionDigits: 6 });
    hints.push(format.format(input) + " in / " + format.format(output) + " out per 1M tokens");
  }
  return hints.join(" · ");
}

export function openRouterPicker({ input, browse, select, example = false }) {
  const note = el("p", { class: "hint", attrs: { role: "status" }, hidden: true });
  const control = el("div", { class: "catalog-picker" }, note);
  let rows = [];
  let preview = false;

  function setNote(text) {
    note.hidden = !text;
    note.textContent = text;
  }

  function showInfo() {
    const row = rows.find(row => row.id === input.value.trim());
    setNote(row ? description(row) : "");
  }

  function use(id, effort) {
    input.value = id;
    input.setCustomValidity("");
    select(id, effort);
    showInfo();
  }

  function parse() {
    const value = input.value.trim();
    const link = page.exec(value);
    if (link && valid(link[1])) {
      use(link[1], link[2]?.toLowerCase());
      if (link[2] && !note.textContent) setNote("Model and reasoning effort taken from the link.");
      return true;
    }
    const ok = valid(value);
    input.setCustomValidity(ok ? "" : "Use a model ID or an OpenRouter model link with an optional reasoning effort.");
    if (!ok) {
      // Do not display a pasted token or retain query parameters in the form.
      if (/^(sk-|https?:)/i.test(value)) {
        input.value = "";
        select("");
      }
      setNote("Enter a model ID or a model page from openrouter.ai. Only reasoningEffort is accepted in a link.");
    }
    return ok;
  }

  // Clear a pasted key or invalid link before the shared draft handler
  // can restore a previous, valid model and make the mistake easy to miss.
  input.addEventListener("input", ev => {
    input.setCustomValidity("");
    if (/^sk-/i.test(input.value.trim()) ||
        (/^https?:/i.test(input.value.trim()) && (ev.inputType !== "insertText" || ev.data?.length > 1))) parse();
    else showInfo();
  }, true);
  input.addEventListener("change", () => { if (input.value.trim()) parse(); });

  if (browse) {
    const search = el("input", { type: "search", placeholder: "Search by provider or model", autocomplete: "off",
      id: "catalog-search", attrs: { "aria-label": "Search OpenRouter models", spellcheck: "false" } });
    const tools = el("input", { type: "checkbox" });
    const count = el("p", { class: "hint", attrs: { role: "status" } });
    const list = el("div", { class: "catalog-results" });
    const panel = el("div", { id: "catalog-panel", hidden: true },
      el("div", { class: "catalog-filters" }, search, el("label", {}, tools, " Tool support")), count, list);
    const button = el("button", { id: "catalog-load", class: "btn sm", type: "button", text: "Browse models",
      attrs: { "aria-expanded": "false" } });
    const toggle = open => {
      if (open && !panel.isConnected) {
        control.append(panel);
        button.setAttribute("aria-controls", panel.id);
      }
      button.textContent = open ? "Close list" : "Browse models";
      button.setAttribute("aria-expanded", String(open));
      panel.hidden = !open;
      if (open) search.focus();
    };
    function filter() {
      const terms = search.value.toLowerCase().trim().split(/\s+/);
      const matches = rows.filter(r => (!tools.checked || r.tools) && terms.every(s => r.id.toLowerCase().includes(s)));
      clear(list);
      count.textContent = (preview ? "Example list · " : "") + (matches.length > 40
        ? "First 40 of " + matches.length + ". Refine your search."
        : matches.length ? matches.length + (matches.length === 1 ? " model" : " models") : "No matches. You can still enter an ID.");
      for (const row of matches.slice(0, 40)) {
        list.append(el("button", {
          type: "button", class: "catalog-item",
          on: { click: () => { use(row.id); toggle(false); input.focus(); } },
        }, el("strong", { text: row.id }), el("span", { class: "hint", text: description(row) })));
      }
    }
    search.addEventListener("input", () => {
      if (/^sk-/i.test(search.value.trim())) search.value = "";
      filter();
    });
    tools.addEventListener("change", filter);
    search.addEventListener("keydown", event => {
      if (event.key === "Enter") {
        event.preventDefault();
        list.firstElementChild?.click();
      }
    });
    button.addEventListener("click", async () => {
      if (!panel.hidden) return toggle(false);
      if (!rows.length) {
        button.disabled = true;
        button.textContent = "Loading models…";
        try {
          const data = await fetchOpenRouterModels();
          if (!control.isConnected) return;
          preview = Boolean(data.preview);
          rows = data.models.filter(r => valid(r?.id));
          if (!rows.length) throw new Error();
          showInfo();
        } catch {
          setNote("Could not load models. Try again or enter an ID.");
          return;
        } finally {
          button.disabled = false;
          button.textContent = "Browse models";
        }
      }
      filter();
      toggle(true);
    });
    control.append(el("div", { class: "actions" }, button,
      el("span", { class: "hint", text: example ? "Example models only" : "Public OpenRouter list · no key sent" })));
  }
  return { control, parse };
}
