// Machines view: attached computers, reachability, post-quantum key exchange, and terminal attach/pair commands.

import { clear, el, formatClockTime, formatDateTime } from "./dom.js";
import { chip, commandBox, empty, kv, mark, notice, panel, skeleton } from "./components.js";

function reachabilityInfo(lastCheck) {
  if (!lastCheck) {
    return {
      markState: "idle",
      chipText: "Not checked yet",
      chipKind: "",
      summary: "Not checked yet. Run Check now to test the connection.",
    };
  }
  const whenRel = formatDateTime(lastCheck.checked_at);
  const whenClock = formatClockTime(lastCheck.checked_at);
  const whenSuffix = whenRel ? " · " + whenRel : "";
  if (lastCheck.reachable === true) {
    return {
      markState: "ok",
      chipText: "Reachable",
      chipKind: "ok",
      summary: "Reachable" + whenSuffix,
      title: whenClock,
    };
  }
  if (lastCheck.reachable === false) {
    return {
      markState: "down",
      chipText: "Not reachable",
      chipKind: "danger",
      summary: "Could not reach this machine" + whenSuffix,
      title: whenClock,
      error: lastCheck.error || "",
    };
  }
  return {
    markState: "idle",
    chipText: "Not checked this session",
    chipKind: "",
    summary: whenRel
      ? "Last recorded check " + whenRel + ". Run Check now to verify reachability."
      : "Run Check now to verify reachability.",
    title: whenClock,
  };
}

function buildKexValue(lastCheck) {
  if (!lastCheck) {
    return el("span", { class: "muted", text: "Not checked yet" });
  }
  if (lastCheck.reachable === false) {
    return el("span", { class: "muted", text: "Unavailable while unreachable" });
  }
  if (lastCheck.pq_kex === true) {
    return el(
      "div",
      { class: "kex-cell" },
      el("span", { class: "kex-label", text: "Protected against future quantum computers" }),
      lastCheck.kex_algorithm
        ? el("code", { class: "kex-alg", text: lastCheck.kex_algorithm })
        : null,
    );
  }
  if (lastCheck.pq_kex === false) {
    return el(
      "div",
      { class: "kex-cell" },
      el("span", { class: "kex-label", text: "Standard key exchange" }),
      lastCheck.kex_algorithm
        ? el("code", { class: "kex-alg", text: lastCheck.kex_algorithm })
        : null,
    );
  }
  return el("span", { class: "muted", text: "Not checked yet" });
}

function buildMachineCard(machine, { isChecking, checkError, onCheckMachine }) {
  const reach = reachabilityInfo(machine.last_check);
  const addressText = machine.target || machine.address || "";

  const checkBtn = el("button", {
    class: "btn sm",
    type: "button",
    disabled: isChecking,
    text: isChecking ? "Checking…" : "Check now",
    on: { click: () => onCheckMachine(machine.name) },
  });

  const head = el(
    "div",
    { class: "machine-card-head" },
    el(
      "div",
      { class: "machine-card-title-wrap" },
      mark(isChecking ? "busy" : reach.markState),
      el(
        "div",
        { class: "machine-card-ident" },
        el("h2", { class: "machine-card-name", text: machine.name || "Machine" }),
        addressText ? el("span", { class: "machine-card-addr", text: addressText }) : null,
      ),
    ),
    el(
      "div",
      { class: "machine-card-actions" },
      chip(isChecking ? "Checking…" : reach.chipText, isChecking ? "accent" : reach.chipKind),
      checkBtn,
    ),
  );

  const reachNode = el("span", {
    text: reach.summary,
    attrs: reach.title ? { title: reach.title } : undefined,
  });

  const details = kv([
    ["Last check", reachNode],
    ["Key exchange", buildKexValue(machine.last_check)],
    [
      "Quantum protection",
      machine.require_pq_kex ? "Required for this machine" : "Not required",
    ],
  ]);

  const card = el("article", { class: "machine-card" }, head, details);

  if (reach.error) {
    card.append(notice("warn", reach.error));
  }
  if (checkError) {
    card.append(notice("danger", checkError));
  }
  if (machine.pair_command) {
    card.append(
      el(
        "div",
        { class: "machine-card-pair" },
        commandBox(machine.pair_command, {
          hint: "Run this in your terminal to pair SSH keys with this machine.",
        }),
      ),
    );
  }

  return card;
}

export function renderMachines(
  root,
  { loading, error, data, checkingNames, checkErrors, onCheckMachine, onRetry },
) {
  clear(root);

  const checkedAt = data && data.checked_at ? data.checked_at : "";

  const page = el(
    "div",
    { class: "view" },
    el(
      "div",
      { class: "page-head" },
      el(
        "div",
        { class: "page-head-main" },
        el("h1", { class: "title", text: "Machines", tabindex: -1 }),
        el("p", {
          class: "lede",
          text: "Other computers attached to Eva over SSH, their connection status, and key exchange protection.",
        }),
        checkedAt
          ? el("p", { class: "checked-stamp", text: "Last updated " + formatDateTime(checkedAt) })
          : null,
      ),
    ),
  );

  if (loading && !data) {
    const loadPanel = panel("Loading machines");
    loadPanel.body.append(skeleton(4, "machines"));
    page.append(loadPanel.el);
    root.append(page);
    return;
  }

  if (error) {
    const retryBtn = el("button", {
      class: "btn sm primary",
      type: "button",
      text: "Try again",
      on: { click: onRetry },
    });
    page.append(notice("danger", error, { title: "Could not load machines", actions: [retryBtn] }));
    root.append(page);
    return;
  }

  const machines = Array.isArray(data && data.machines) ? data.machines : [];
  const addCommand = (data && data.add_command) || "eva machines add <name> <user@host>";

  if (!machines.length) {
    const emptyPanel = panel("Attached machines", { count: 0 });
    emptyPanel.body.append(
      empty("No machines attached yet", {
        detail:
          "Attaching a machine lets Eva run builds, tests, or local models on another computer over SSH.",
        extra: commandBox(addCommand, {
          hint: "Run this in your terminal to attach a machine to Eva.",
        }),
      }),
    );
    page.append(emptyPanel.el);
    root.append(page);
    return;
  }

  const grid = el("div", { class: "machine-grid" });
  for (const machine of machines) {
    const isChecking = Boolean(checkingNames && checkingNames.has(machine.name));
    const checkError = (checkErrors && checkErrors[machine.name]) || "";
    grid.append(
      buildMachineCard(machine, {
        isChecking,
        checkError,
        onCheckMachine,
      }),
    );
  }
  page.append(grid);

  const attachPanel = panel("Attach another machine");
  attachPanel.body.append(
    commandBox(addCommand, {
      hint: "Run this in your terminal to attach another computer to Eva over SSH.",
    }),
  );
  page.append(attachPanel.el);

  root.append(page);
}
