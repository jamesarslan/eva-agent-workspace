// A small, local vocabulary. Match a whole request or show help. Nothing here
// calls the daemon, sends a prompt to Chat or records a request history.
import { el } from "./dom.js";

const command = /^\/(?:settings|inställningar|installningar)(?=$|[\s:,.!?])/iu;
export function isSettingsCommand(text) {
  return command.test(String(text || "").trimStart());
}

function browserLanguage() {
  return /^sv\b/i.test(navigator.language) ? "sv" : "en";
}

const changes = {
  theme: {
    title: ["Appearance", "Utseende"],
    values: { dark: ["Dark", "Mörkt"], light: ["Light", "Ljust"], system: ["System", "Systemets tema"] },
    detail: ["Changes Eva’s colors in this browser.", "Ändrar Evas färger i den här webbläsaren."],
  },
  start: {
    title: ["Start page", "Startsida"],
    values: { today: ["Today", "Idag"], chat: ["Chat", "Chatt"] },
    detail: ["Takes effect the next time you open Eva. Direct links still work.",
      "Gäller nästa gång du öppnar Eva. Direktlänkar fungerar som vanligt."],
  },
  level: {
    title: ["Sidebar", "Sidofält"],
    values: { chat: ["Essentials", "Det viktigaste"], work: ["All options", "Alla val"], build: ["Everything", "Allt"] },
    detail: ["Changes how much Models, Templates and Settings show. Permissions and safety stay the same.",
      "Ändrar hur mycket som visas i Modeller, Mallar och Inställningar. Behörigheter och säkerhetsnivå är oförändrade."],
  },
};

const destinations = {
  teach: {
    href: "#/templates/draft-skill",
    title: ["Draft a skill", "Skapa ett utkast"],
    detail: ["Open a template and describe two examples without private details. Review the prompt before sending it to a model. Nothing gets installed.",
      "Öppna en mall och beskriv två exempel utan privata uppgifter. Granska frågan innan du skickar den till en modell. Inget installeras."],
  },
  skills: {
    href: "#/plugins?tab=kits",
    title: ["Browse starter kits", "Visa startpaket"],
    detail: ["Open a starter kit under Plugins to see its included skills.",
      "Öppna ett startpaket under Plugins för att se vilka färdigheter som ingår."],
  },
  messaging: {
    href: "#/settings?section=messaging",
    title: ["Open Messaging", "Öppna meddelanden"],
    detail: ["Pair Telegram or WhatsApp Business in Settings → Messaging. Use Practice commands to try a chat offline. Enter tokens only in the setup form.",
      "Anslut Telegram eller WhatsApp Business i Settings → Messaging. Prova kommandona utan konto. Ange nycklar endast i formuläret för anslutning."],
  },
  account: {
    href: "#/models",
    title: ["Open model accounts", "Öppna modellkonton"],
    detail: ["In Models, choose Add an account. OpenRouter Free is a separate account for free models. Keep keys and codes out of this guide.",
      "I Models väljer du Add an account. OpenRouter Free är ett eget konto för gratismodeller. Skriv inga nycklar eller koder här."],
  },
  setup: {
    href: "#/first-steps",
    title: ["Open First steps", "Öppna First steps"],
    detail: ["Review this computer and choose how to connect a model. You decide which checks to run.",
      "Granska datorn och välj hur du vill ansluta en modell. Du väljer själv vilka kontroller som ska köras."],
  },
};

// Keep both languages paired with the same small set of explicit actions.
// Exact matches avoid mistaking a negation or a longer request for consent.
const phrases = [
  ["teach", "", /^(?:teach eva (?:a|this|my)(?: new)? (?:task|routine|skill|workflow)|(?:make|create|draft|write|learn) (?:a |a new |this )?skill)$/,
    /^(?:lär eva (?:en |min |den här )(?:ny )?(?:uppgift|rutin|färdighet)|(?:skapa|skriv) (?:en )?(?:ny )?färdighet)$/],
  ["theme", "dark", /^(?:(?:use|switch to|enable|turn on|set|make (?:eva|it)|(?:set|change) (?:the )?(?:theme|appearance) to) )?dark(?:er| mode| theme)?$/,
    /^(?:(?:använd|byta? till|växla till|aktivera|slå på|jag vill ha|göra? eva) )?mörk(?:t(?: läge| tema)?|are)?$/],
  ["theme", "light", /^(?:(?:use|switch to|enable|turn on|set|make (?:eva|it)|(?:set|change) (?:the )?(?:theme|appearance) to) )?light(?:er| mode| theme)?$/,
    /^(?:(?:använd|byta? till|växla till|aktivera|slå på|jag vill ha|göra? eva) )?ljus(?:t(?: läge| tema)?|are)?$/],
  ["theme", "system", /^(?:(?:follow|use|switch to) (?:my |the )?)?(?:system|device)(?: appearance| theme| settings)?$/,
    /^(?:(?:följ|använd|byta? till) )?(?:systemets|datorns|enhetens)(?: utseende| tema| inställningar)$/],
  ["start", "today", /^(?:start (?:on|with|in) today|(?:open|show) today first|(?:make|set|use) today (?:as )?(?:my |the )?(?:start page|start screen|home page|homepage))$/,
    /^(?:starta (?:med|på|i) i ?dag|(?:öppna|visa) i ?dag först|(?:välj|använd|ha|visa|sätt) i ?dag som (?:min )?startsida)$/],
  ["start", "chat", /^(?:start (?:on|with|in) chat|(?:open|show) chat first|(?:make|set|use) chat (?:as )?(?:my |the )?(?:start page|start screen|home page|homepage))$/,
    /^(?:starta (?:med|på|i) chat(?:t|ten)?|(?:öppna|visa) chat(?:t|ten)? först|(?:välj|använd|ha|visa|sätt) chat(?:t|ten)? som (?:min )?startsida)$/],
  ["level", "chat", /^(?:show (?:fewer (?:tools|options)|less|(?:only )?(?:the )?essentials)|simplify (?:the )?sidebar)$/,
    /^(?:visa (?:färre (?:verktyg|val)|mindre|(?:bara )?det viktigaste)|förenkla sidofältet)$/],
  ["level", "work", /^(?:show (?:more|all) (?:tools|options)|show more in (?:the )?sidebar|expand (?:the )?sidebar)$/,
    /^(?:visa (?:fler|alla) (?:verktyg|val)|visa mer i sidofältet|utöka sidofältet)$/],
  ["skills", "", /^(?:(?:show|view|browse|find|open|list)(?: me)? )?(?:my |available |bundled )?(?:skills|starter kits)$/,
    /^(?:(?:visa|öppna|hitta|lista)(?: mig)? )?(?:mina |tillgängliga )?(?:färdigheter|startpaket|verktygspaket|kompetenser)$/],
  ["messaging", "", /^(?:(?:open|add|connect|pair|set up|configure|manage) )?(?:(?:a|my) )?(?:messaging|telegram(?: bot)?|whatsapp(?: business)?)$/,
    /^(?:(?:öppna|anslut|koppla|konfigurera) )?(?:meddelanden|telegram(?:bot)?|whatsapp(?: business)?)$/],
  ["account", "", /^(?:(?:add|connect|manage|set up|configure|review) )?(?:(?:a|an|my) )?(?:named |new )?(?:model account|model connection|openrouter(?: free)?(?: account)?)s?$/,
    /^(?:(?:lägg till|anslut|hantera|ställ in|konfigurera) )?(?:en |ett |mitt )?(?:nytt |namngivet )?(?:modell|modellkonto|modellanslutning|openrouter(?:-konto| konto)?)$/],
  ["setup", "", /^(?:get started|getting started|help me get started|first steps|set up eva|setup)$/,
    /^(?:kom igång|komma igång|hjälp mig (?:att )?komma igång|första stegen|ställ in eva)$/],
];

function parseRequest(raw, language) {
  // Chat can hold a long message. Never truncate a compound request into a match.
  if (raw.length > 240) {
    return { kind: "long", language: /^\s*\/inst[äa]llningar/iu.test(raw) ? "sv" : language };
  }
  const clean = raw.trim().normalize("NFC").toLowerCase();
  const text = clean.replace(command, "").replace(/^[:\s]+|[.?!\s]+$/g, "")
    .replace(/\s+/g, " ")
    .replace(/^(?:please |can you |could you |kan du |skulle du kunna |snälla )/, "")
    .replace(/,? (?:please|tack)$/, "")
    .replace(/^(?:set|change) (?:my |the )?(?:start page|start screen|home page|homepage) to /, "start on ")
    .replace(/^(?:byta?|ändra|sätt) (?:min )?startsida(?:n)? till /, "starta med ");
  for (const [kind, value, en, sv] of phrases) {
    if (en.test(text)) return { kind, value, language: "en" };
    if (sv.test(text)) return { kind, value, language: "sv" };
  }
  const swedish = /^\/inst[äa]llningar/.test(clean) || /[åäö]/.test(text) || text === "exempel";
  const help = !text || /^(?:help|examples|hjälp|exempel)$/.test(text);
  return { kind: help ? "help" : "unknown", language: swedish ? "sv" : help && text ? "en" : language };
}

export function settingsGuideButton(onOpen) {
  if (!onOpen) return null;
  const lang = browserLanguage();
  return el("button", {
    id: "settings-guide-open", type: "button", class: "btn sm", lang,
    text: lang === "sv" ? "Inställningshjälp" : "Settings guide",
    attrs: { "aria-haspopup": "dialog" },
    on: { click: () => onOpen() },
  });
}

let dismiss = null;
export function closeSettingsGuide() {
  dismiss?.();
}

export function showSettingsGuide(raw, { read, save }) {
  closeSettingsGuide();
  let proposal = parseRequest(raw, browserLanguage());
  const opener = document.activeElement?.id;
  const dialog = el("dialog", {
    class: "dialog settings-guide",
    attrs: { "aria-labelledby": "guide-title", "aria-describedby": "guide-privacy" },
  });
  const title = el("h2", { id: "guide-title", class: "dialog-title" });
  const language = el("button", {
    type: "button", class: "btn sm quiet",
    on: { click: () => {
      proposal.language = proposal.language === "sv" ? "en" : "sv";
      render();
    } },
  });
  const close = el("button", { class: "btn sm", type: "button", on: { click: closeSettingsGuide } });
  const prompt = el("input", {
    id: "guide-prompt", type: "text", autocomplete: "off",
    attrs: { "aria-describedby": "guide-privacy", spellcheck: "false" },
    on: { input: () => {
      proposal = { language: proposal.language, kind: "help" };
      output.replaceChildren();
    } },
  });
  const review = el("button", { class: "btn sm primary", type: "submit", id: "guide-preview" });
  const featured = el("div", { class: "guide-suggestions" });
  const remaining = el("div", { class: "guide-suggestions" });
  const moreLabel = el("span");
  const more = el("details", { class: "guide-more disclosure-row" },
    el("summary", { class: "disclosure-summary is-no-mark" }, moreLabel,
      el("span", { class: "disclosure-desc" }, "Chat · ", el("code", { text: "/settings" }))),
    remaining);
  const examples = el("div", { class: "guide-examples", attrs: { role: "group" } }, featured, more);
  const privacy = el("p", { class: "hint", id: "guide-privacy" });
  const label = el("label", { class: "field-label", htmlFor: prompt.id });
  const output = el("div", { id: "guide-result", attrs: { "aria-live": "polite", "aria-atomic": "true" } });
  const form = el("form", { attrs: { autocomplete: "off" }, on: { submit: (event) => {
    event.preventDefault();
    preview(prompt.value);
  } } }, label, el("div", { class: "guide-entry" }, prompt, review), privacy);

  function preview(value) {
    proposal = parseRequest(value, proposal.language);
    prompt.value = "";
    render();
  }

  function render() {
    const { kind, value } = proposal;
    const sv = proposal.language === "sv";
    const pick = (pair) => pair[sv ? 1 : 0];
    dialog.lang = proposal.language;
    title.textContent = sv ? "Inställningshjälp" : "Settings guide";
    language.lang = sv ? "en" : "sv";
    language.textContent = sv ? "English" : "Svenska";
    close.textContent = sv ? "Stäng" : "Close";
    label.textContent = sv ? "Vad vill du ändra?" : "What would you like to change?";
    prompt.placeholder = sv ? "Byt till mörkt läge" : "Switch to dark mode";
    privacy.textContent = sv
      ? "Fungerar utan modell. Din fråga stannar i webbläsaren. Skriv inga nycklar eller lösenord."
      : "Works without a model. Your request stays in this browser. Leave out keys and passwords.";
    review.textContent = sv ? "Förhandsvisa" : "Preview";
    const examplesText = sv
      ? ["Mörkt läge", "Öppna Idag först", "Lär Eva en rutin", "Ljust läge", "Följ systemets tema", "Öppna chatten först",
          "Visa fler val", "Visa färre val", "Visa färdigheter", "Anslut en modell", "Kom igång", "Anslut Telegram"]
      : ["Dark mode", "Open Today first", "Teach Eva a task", "Light mode", "Follow system theme", "Open Chat first",
          "Show more options", "Show fewer options", "Browse skills", "Set up OpenRouter", "Get started", "Connect Telegram"];
    examples.setAttribute("aria-label", sv ? "Förhandsvisa ett exempel" : "Preview an example");
    const buttons = examplesText.map((text) => el("button", {
      type: "button", class: "btn sm", text, on: { click: () => preview(text) },
    }));
    moreLabel.textContent = kind === "help" ? pick(["More examples", "Fler exempel"]) : pick(["Examples", "Exempel"]);
    more.open = false;
    featured.replaceChildren(...(kind === "help" ? buttons.splice(0, 3) : []));
    remaining.replaceChildren(...buttons);
    output.replaceChildren();
    if (kind === "help") return;
    const storageError = pick(["Can’t read browser storage. Check site settings and try again.",
      "Kan inte läsa webbläsarens lagring. Kontrollera webbplatsens inställningar och försök igen."]);
    const preference = changes[kind] ? read(kind) : null;
    if (kind === "long") {
      output.append(el("p", { text: sv
        ? "Inget har ändrats. Fråga om en inställning i taget med högst 240 tecken."
        : "Nothing changed. Ask for one setting in 240 characters or fewer." }));
    } else if (kind === "unknown") {
      output.append(el("p", { text: sv
        ? "Inget har ändrats. Prova ett exempel i taget. Här kan du inte ändra behörigheter."
        : "Nothing changed. Try one example at a time. This guide can’t change permissions." }));
    } else if (destinations[kind]) {
      const item = destinations[kind];
      output.append(
        el("p", { text: pick(item.detail) }),
        el("a", { class: "btn sm primary", href: item.href, text: pick(item.title), on: { click: closeSettingsGuide } }),
      );
    } else if (!preference) {
      output.append(el("p", { text: storageError }));
    } else {
      const option = changes[kind];
      const { current, stored } = preference;
      const apply = el("button", {
        type: "button", class: "btn sm primary", id: "guide-apply",
        text: sv ? "Spara ändringen" : "Apply change",
        on: { click: () => {
          if (!dialog.open || !output.contains(apply)) return;
          let message;
          const latest = read(kind);
          if (!latest) {
            message = storageError;
          } else if (current !== latest.current || stored !== latest.stored) {
            message = sv ? "Inställningen har ändrats. Förhandsvisa igen." : "This setting changed. Preview it again.";
          } else if (!save(kind, value)) {
            message = sv ? "Webbläsaren kunde inte spara ändringen. Kontrollera webbplatsens inställningar."
              : "This browser couldn’t save the change. Check site settings and try again.";
          } else {
            message = sv ? "Sparat i den här webbläsaren." : "Saved in this browser.";
          }
          output.replaceChildren(el("p", { text: message }));
          proposal = { language: proposal.language, kind: "help" };
          close.focus();
        } },
      });
      const column = (caption, key) => el("div", {}, el("dt", { text: caption }),
        el("dd", { text: pick(option.values[key]) }));
      output.append(
        el("h3", { text: pick(option.title) }),
        el("dl", { class: "guide-comparison" },
          column(sv ? "Nu" : "Current", current),
          column(sv ? "Förslag" : "Proposed", value)),
        el("p", { text: pick(option.detail) }),
        current === value ? el("strong", { text: sv ? "Redan valt." : "Already selected." }) : apply,
      );
    }
    output.tabIndex = -1;
    output.focus({ preventScroll: true });
    output.scrollIntoView({ block: "nearest" });
  }

  dialog.append(
    el("div", { class: "dialog-head" }, title, language, close),
    el("div", { class: "dialog-body" }, form, output, examples),
  );
  dismiss = () => {
    dismiss = null;
    prompt.value = "";
    window.removeEventListener("pagehide", closeSettingsGuide);
    dialog.close();
    dialog.remove();
    document.getElementById(opener)?.focus({ preventScroll: true });
  };
  window.addEventListener("pagehide", closeSettingsGuide);
  dialog.addEventListener("cancel", (event) => { event.preventDefault(); closeSettingsGuide(); });
  document.body.append(dialog);
  dialog.showModal();
  render();
  if (proposal.kind === "help") prompt.focus();
}
