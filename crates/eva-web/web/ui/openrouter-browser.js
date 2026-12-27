// The local return page can only deliver a short-lived code to the tab that
// created this request. The verifier and final key stay with the daemon.
import { inMacApp } from "./api.js";
import { el } from "./dom.js";

export function validApprovalCode(value) {
  return typeof value === "string" && value.length > 0 && value.length <= 2048 &&
    /^[!-~]+$/.test(value) && !/[:?#&]/.test(value);
}

export function acceptsLocalReturn(origin) {
  return ["http:", "https:"].includes(origin.protocol) &&
    ["localhost", "127.0.0.1"].includes(origin.hostname) &&
    (origin.pathname === "/app/" || origin.pathname === "/app/index.html");
}

export function openRouterApproval({ url, shared, secret, submit, complete }) {
  const box = el("div", { class: "router-approval" });
  const link = el("a", {
    class: "btn primary sm", href: url, target: "_blank", rel: "noopener noreferrer",
    text: "Continue to OpenRouter ↗",
    attrs: { "aria-label": "Continue to OpenRouter in a new tab" },
  });
  const help = el("small", { class: "hint", attrs: { role: "status" } });
  const manual = el("label", {}, el("span", { class: "field-label", text: "Authorization code" }), secret);
  // The return page opens in the browser, and from there no code reaches the app.
  const local = shared && !inMacApp() && acceptsLocalReturn(location) && window.isSecureContext &&
    typeof BroadcastChannel === "function" && typeof crypto?.getRandomValues === "function";
  const method = el("div", { class: "segmented", attrs: { role: "group", "aria-label": "Finish sign-in" } });
  const option = (label, automatic) => el("button", {
    class: "seg-btn", type: "button", text: label, on: { click: () => select(automatic) },
  });
  const autoOption = option("This browser", true);
  const codeOption = option("Paste a code", false);
  method.append(autoOption, codeOption);
  // A prefill is a suggestion on the provider's page, never a promise
  // about the actual account limits. Leave existing sign-ins unchanged.
  const trial = el("input", { type: "checkbox", id: "openrouter-trial" });
  const terms = el("label", { class: "router-trial" }, trial, el("span", {},
    el("strong", { text: "Suggest $5 for one day" }),
    el("small", { class: "hint", text: "Confirm both on OpenRouter." })));
  let channel = null;
  let state = "";
  let closed = false;
  function detach() {
    if (channel) {
      channel.onmessage = null;
      channel.close();
      channel = null;
    }
    state = "";
  }
  function updateLink() {
    const next = new URL(url);
    if (state) {
      next.searchParams.set("callback_url", location.origin + "/app/openrouter.html");
      next.searchParams.set("state", state);
    }
    if (shared && trial.checked) {
      next.searchParams.set("limit", "5");
      next.searchParams.set("expiration", "1-day");
    }
    link.href = next.href;
  }
  function select(automatic) {
    if (closed) return;
    detach();
    secret.value = "";
    if (automatic && local) {
      try {
        state = Array.from(crypto.getRandomValues(new Uint8Array(16)),
          (n) => n.toString(16).padStart(2, "0")).join("");
        const inbox = new BroadcastChannel("eva-openrouter-" + state);
        channel = inbox;
        inbox.onmessage = ({ data, origin }) => {
          if (closed || channel !== inbox || origin !== location.origin ||
              data?.state !== state || !validApprovalCode(data?.code)) return;
          inbox.postMessage({ received: true });
          complete(data.code);
        };
      } catch {
        detach();
        method.hidden = true;
      }
    }
    const auto = Boolean(channel);
    autoOption.setAttribute("aria-pressed", String(auto));
    codeOption.setAttribute("aria-pressed", String(!auto));
    submit.hidden = manual.hidden = auto;
    submit.textContent = "Complete sign-in";
    secret.required = !auto;
    help.textContent = auto
      ? "Leave Eva open. Check the account and limit on OpenRouter before approving."
      : "Check the account and limit on OpenRouter. Paste only its approval code here within 10 minutes.";
    updateLink();
  }
  if (local) box.append(method);
  if (shared) box.append(terms);
  box.append(link, help, manual);
  trial.addEventListener("change", () => select(Boolean(channel)));
  select(local);
  return {
    element: box,
    automatic: () => Boolean(channel),
    close() {
      closed = true;
      detach();
      link.removeAttribute("href");
      box.inert = true;
      secret.required = true;
    },
  };
}
