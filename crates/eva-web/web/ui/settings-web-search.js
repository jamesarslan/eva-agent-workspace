// The setting for web search: which source agents ask first, a SearXNG address, or no search.
import { clear, el } from "./dom.js";
import { customSelect, notice, panel } from "./components.js";
import { request } from "./api.js";

const PATH = "/api/settings/web-search";
const WORDS = {
  auto: "Automatic",
  own: "Only my own search service",
  off: "Off",
};

export function updateWebSearch(setting, change) {
  const { sources, searxng_url, resume_sources } = setting;
  return request(PATH, { method: "PUT", body: {
    sources, searxng_url, ...change, expected: { sources, searxng_url, resume_sources },
  } });
}

function setupGuide() {
  return el("details", { class: "web-search-setup" },
    el("summary", { text: "Set up SearXNG and Firecrawl Local" }),
    el("p", { class: "hint", text: "Run the balanced setup on the computer running Eva." }),
    el("code", { text: "eva setup --batteries balanced" }),
    el("p", { class: "hint", text: "Or install just these two tools." }),
    el("code", { text: "eva batteries install searxng firecrawl" }),
    el("p", { class: "hint", text: "The SearXNG installer needs Docker 28 or later. Firecrawl Local is a Rust tool for reading public pages on macOS and Linux. It’s separate from a Firecrawl search service." }));
}

function searchPolicy(sources) {
  if (sources === "off") return "Search is off. Agents can still read public pages by address.";
  if (sources === "own") return "Eva asks only your configured services, with no public fallback.";
  const first = sources === "auto" ? "Automatic tries your configured services before public sources."
    : "If the first source returns no results, Eva tries the next one.";
  return first + " Choose “Only my own search service” to skip public fallbacks.";
}

// Settings are drawn again after every change on the page. One panel stays, so a typed address does.
let shown = null;

export function webSearchPanel() {
  shown ||= build();
  shown.load();
  return shown.el;
}

function build() {
  const p = panel("Web search", { id: "settings-web-search-panel" });
  p.el.dataset.level = "chat";
  const content = el("div", { class: "memory-panel-content" });
  p.body.append(content);
  let setting = null, busy = "", said = null, draft = null;

  async function run(what, work, done) {
    busy = what;
    said = null;
    draw();
    try {
      const answer = await work();
      said = done(answer);
    } catch (error) {
      said = ["danger", error?.message || "Eva did not answer. Try again."];
    }
    busy = "";
    draw();
  }

  const save = change => run("searxng_url" in change ? "address" : "mode", () => updateWebSearch(setting, change), answer => {
    setting = answer;
    if ("searxng_url" in change) draft = null;
    if (!answer.enabled) return ["ok", "Saved. Web tools are still off in Eva’s settings file."];
    return ["ok", answer.sources === "off" ? "Saved. Web search is off." : "Saved. The change applies to the next message."];
  });

  const tryIt = () => run("try", () => request(PATH + "/try", { method: "POST", body: {} }), answer => {
    const missed = (answer.missed || []).join(". ");
    const seconds = (answer.millis / 1000).toFixed(1);
    return [missed ? "warn" : "ok", (answer.source ? answer.source + " answered in " + seconds + " seconds." : "No source found anything.") +
      (missed ? " " + missed + "." : "")];
  });

  function choices() {
    const known = setting.known.filter(source => source.ready || source.id === setting.sources).map(source => ({
      value: source.id, label: source.title + " first" + (!source.ready ? " (not set up)" : source.own ? " (your own)" : ""),
    }));
    return [
      { value: "auto", label: WORDS.auto },
      ...known,
      { value: "own", label: WORDS.own },
      { value: "off", label: WORDS.off },
    ];
  }

  function draw() {
    clear(content);
    if (!setting) {
      content.append(said ? notice(...said) : el("p", { class: "muted", text: "Loading…" }));
      return;
    }
    if (setting.problem) content.append(notice("danger", setting.problem));
    if (!setting.enabled) content.append(notice("warn", "Eva’s settings file disables built-in search and page reading."));
    if (said) content.append(notice(...said));
    const pick = customSelect({
      id: "web-search-sources", ariaLabel: "Which source agents ask first", value: setting.sources,
      disabled: Boolean(busy), options: choices(), onChange: sources => save({ sources }),
    });
    const canSearch = setting.enabled && setting.sources !== "off" && setting.order.length > 0;
    const tryButton = el("button", { class: "btn sm", id: "web-search-try", type: "button",
      text: busy === "try" ? "Searching…" : "Try a search", on: { click: tryIt } });
    const address = el("input", { id: "web-search-searxng", type: "url", value: draft ?? setting.searxng_url,
      placeholder: "http:" + "//127.0.0.1:8080", autocomplete: "off", spellcheck: false, disabled: Boolean(busy),
      attrs: { "aria-describedby": "web-search-address-hint" } });
    const hint = el("p", { class: "hint", id: "web-search-address-hint", attrs: { role: "status" } });
    const store = el("button", { class: "btn sm", type: "submit", text: busy === "address" ? "Saving…" : "Save address" });
    function syncAddress() {
      const needsAddress = setting.sources === "searxng" && !address.value.trim();
      const changed = address.value.trim() !== setting.searxng_url;
      store.disabled = Boolean(busy) || !changed || needsAddress;
      tryButton.disabled = Boolean(busy) || !canSearch || changed;
      address.setAttribute("aria-invalid", String(needsAddress));
      hint.textContent = needsAddress ? "Choose another search mode before removing the SearXNG address."
        : changed ? "Save the address to apply it. Your search mode stays the same."
          : (setting.searxng_url ? "Address saved. " : "") + "Enable JSON in search.formats on your SearXNG server.";
    }
    address.addEventListener("input", () => {
      draft = address.value === setting.searxng_url ? null : address.value;
      syncAddress();
    });
    syncAddress();
    const form = el("form", { class: "web-search-address", on: { submit: event => {
      event.preventDefault();
      if (!store.disabled) save({ searxng_url: address.value.trim() });
    } } }, address, store);
    content.append(
      el("div", { class: "field" }, el("span", { class: "field-label", text: "Search with" }), pick,
        canSearch && el("p", { class: "hint", id: "web-search-order", text: setting.order.join(" → ") }),
        setting.enabled && el("p", { class: "hint", text: searchPolicy(setting.sources) }),
        setting.kitesurf && el("p", { class: "hint", text: "Public page reads use hosted Kitesurf. Cloudflare receives the page address. Free-search routines stay separate." }),
        setting.enabled && setting.sources === "own" && !canSearch &&
          el("p", { class: "hint", text: "Add a SearXNG address or configure a Firecrawl service to search." })),
      el("div", { class: "field" },
        el("label", { class: "field-label", attrs: { for: "web-search-searxng" }, text: "SearXNG address · Free and recommended" }),
        form, hint,
        el("p", { class: "hint", text: "Each source sees your search terms. Even a local SearXNG server forwards them to its search engines." }),
        setting.enabled && setting.sources !== "off" && !setting.searxng_url && setupGuide()),
      el("div", { class: "actions" }, tryButton,
        canSearch && el("span", { class: "hint", text: "Sends “weather forecast” using the saved settings." })),
    );
  }

  let loading = false;
  async function load() {
    if (loading || busy) return;
    loading = true;
    const previous = setting;
    try {
      const answer = await request(PATH);
      if (!busy && previous === setting && JSON.stringify(answer) !== JSON.stringify(setting)) {
        setting = answer;
        said = null;
        draw();
      }
    } catch (error) {
      if (busy || previous !== setting) return;
      setting = null;
      said = ["danger", error?.message || "Could not load the web search setting."];
      draw();
    } finally {
      loading = false;
    }
  }

  draw();
  return { el: p.el, load };
}
