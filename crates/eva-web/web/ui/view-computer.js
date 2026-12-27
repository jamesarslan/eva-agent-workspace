// "This computer" view: hardware summary, health checks (doctor), and running model servers.

import { clear, el, formatDateTime } from "./dom.js";
import { chip, commandBox, empty, mark, notice, panel, skeleton } from "./components.js";

const COMMAND_PREFIX_RE =
  /^(?:sudo|chmod|chown|systemctl|brew|apt(?:-get)?|dnf|yum|pacman|eva|wb|ollama|docker|git|curl|winget|cargo|rustup|npm|npx|python3?|pip3?|ssh(?:-keygen)?|mkdir|export|setx)\s+/;

function finishSentence(text) {
  const clean = String(text || "")
    .replace(/\s+/g, " ")
    .replace(/\s+([,.;:])/g, "$1")
    .replace(/[;:]\s*$/, "")
    .trim();
  if (!clean) return "";
  return /[.!?]$/.test(clean) ? clean : clean + ".";
}

export function parseDoctorFix(rawFix) {
  const text = String(rawFix || "").trim();
  if (!text) return { sentence: "", command: "" };

  // 1. "Run: <command>"
  const runColon = text.match(/^run\s*:\s*(.+)$/i);
  if (runColon && runColon[1].trim()) {
    return {
      sentence: "Run this command in your terminal.",
      command: runColon[1].trim().replace(/\.$/, ""),
    };
  }

  // 2. "...; run \"<command>\", ..." or "run `<command>`"
  const quotedRun = text.match(/(?:^|[;,.]\s*|\s+)run\s+["'`]([^"'`]+)["'`]/i);
  if (quotedRun && quotedRun[1].trim()) {
    const command = quotedRun[1].trim();
    const before = text.slice(0, quotedRun.index).replace(/[;,:\s]+$/, "").trim();
    const after = text
      .slice(quotedRun.index + quotedRun[0].length)
      .replace(/^[,;\s]+/, "")
      .trim();
    let sentence = "";
    if (before && after) sentence = before + ", " + after;
    else if (before) sentence = before;
    else if (after) sentence = "Run this command in your terminal, " + after;
    else sentence = "Run this command in your terminal.";
    return { sentence: finishSentence(sentence), command };
  }

  // 3. Backtick-wrapped command inside a sentence
  const backtick = text.match(/`([^`]+)`/);
  if (backtick && backtick[1].trim()) {
    const command = backtick[1].trim();
    const before = text.slice(0, backtick.index).replace(/\b(?:with|using|via|by running|run)\s*$/i, "").trim();
    const after = text.slice(backtick.index + backtick[0].length).replace(/^\./, "").trim();
    const joined = [before, after].filter(Boolean).join(" ").trim();
    return {
      sentence: finishSentence(joined || "Run this command in your terminal."),
      command,
    };
  }

  // 4. Parenthesized platform command e.g. "(on Linux: sudo systemctl start docker)"
  const parenCmd = text.match(/\((?:on\s+[a-z0-9\s]+:\s*)?([^()]+)\)/i);
  if (parenCmd && COMMAND_PREFIX_RE.test(parenCmd[1].trim())) {
    const command = parenCmd[1].trim();
    const cleaned = (text.slice(0, parenCmd.index) + " " + text.slice(parenCmd.index + parenCmd[0].length)).trim();
    return {
      sentence: finishSentence(cleaned || "Run this command in your terminal."),
      command,
    };
  }

  // 5. Bare command string
  if (COMMAND_PREFIX_RE.test(text)) {
    return {
      sentence: "Run this command in your terminal.",
      command: text.replace(/\.$/, ""),
    };
  }

  return { sentence: finishSentence(text), command: "" };
}

function doctorMarkState(status) {
  switch (String(status || "").toLowerCase()) {
    case "ok":
      return "ok";
    case "warn":
      return "warn";
    case "fail":
      return "down";
    default:
      return "idle";
  }
}

function doctorStatusLabel(status) {
  switch (String(status || "").toLowerCase()) {
    case "ok":
      return "Ready";
    case "warn":
      return "Needs attention";
    case "fail":
      return "Problem";
    case "skip":
      return "Skipped";
    default:
      return "Checked";
  }
}

function doctorChipKind(status) {
  switch (String(status || "").toLowerCase()) {
    case "ok":
      return "ok";
    case "warn":
      return "warn";
    case "fail":
      return "danger";
    default:
      return "";
  }
}

function formatGib(val) {
  if (typeof val !== "number" || !Number.isFinite(val)) return "";
  return val >= 10 ? val.toFixed(1) + " GiB" : val.toFixed(2) + " GiB";
}

function formatBackend(backend) {
  switch (String(backend || "").toLowerCase()) {
    case "cuda":
      return "NVIDIA CUDA";
    case "vulkan":
      return "Vulkan GPU";
    case "metal":
      return "Apple Metal";
    case "cpu":
      return "CPU only";
    default:
      return backend || "Unknown";
  }
}

function formatOs(os, arch) {
  const osName =
    os === "darwin" || os === "macos" ? "macOS" : os === "windows" ? "Windows" : os === "linux" ? "Linux" : os || "Unknown";
  return arch ? osName + " (" + arch + ")" : osName;
}

function buildHardwarePanel(hwReport) {
  const p = panel("Hardware");
  const hw = hwReport && hwReport.hardware;
  if (!hw) {
    p.body.append(empty("No hardware information yet"));
    return p.el;
  }

  const primaryGpu =
    Array.isArray(hw.gpus) && hw.gpus.length
      ? hw.gpus[typeof hw.primary === "number" ? hw.primary : 0] || hw.gpus[0]
      : null;

  const gpuTitle = primaryGpu ? primaryGpu.name : hw.backend === "cpu" ? "No dedicated GPU" : hw.label || "Unknown";
  const gpuSub =
    typeof hw.memory_gib === "number"
      ? formatGib(hw.memory_gib) +
        (typeof hw.free_gib === "number" ? " (" + formatGib(hw.free_gib) + " free)" : "") +
        " · " +
        formatBackend(hw.backend)
      : formatBackend(hw.backend);

  const ramValue = typeof hw.ram_gib === "number" ? formatGib(hw.ram_gib) : "Unknown";
  const ramSub =
    typeof hw.ram_free_gib === "number"
      ? formatGib(hw.ram_free_gib) + " available right now"
      : hw.unified
        ? "Shared unified memory"
        : "";

  const grid = el(
    "div",
    { class: "local-summary-grid" },
    el(
      "div",
      { class: "local-stat" },
      el("span", { class: "local-stat-label", text: "System" }),
      el("span", { class: "local-stat-value", text: formatOs(hw.os, hw.arch) }),
      el("span", {
        class: "local-stat-sub",
        text: hw.cpu ? hw.cpu + (hw.cpu_cores ? " · " + hw.cpu_cores + " cores" : "") : "",
      }),
    ),
    el(
      "div",
      { class: "local-stat" },
      el("span", { class: "local-stat-label", text: "Memory" }),
      el("span", { class: "local-stat-value", text: ramValue }),
      ramSub ? el("span", { class: "local-stat-sub", text: ramSub }) : null,
    ),
    el(
      "div",
      { class: "local-stat" },
      el("span", { class: "local-stat-label", text: "Graphics" }),
      el("span", { class: "local-stat-value", text: gpuTitle }),
      el("span", { class: "local-stat-sub", text: gpuSub }),
    ),
  );

  p.body.append(grid);

  if (Array.isArray(hw.notes) && hw.notes.length) {
    const notes = el("div", { class: "local-notes" });
    for (const note of hw.notes) {
      notes.append(el("p", { text: note }));
    }
    p.body.append(notes);
  }

  return p.el;
}

/** One check. `action` takes the place of the written next step when Eva can do it herself. */
export function doctorRow(row, action = null) {
  const isFail = String(row.status || "").toLowerCase() === "fail";
  const parsedFix = !action && row.fix ? parseDoctorFix(row.fix) : null;
  const fixNode =
    parsedFix && (parsedFix.sentence || parsedFix.command)
      ? el(
          "div",
          { class: "doctor-fix" + (isFail ? " is-fail" : "") },
          parsedFix.sentence
            ? el("p", { class: "doctor-fix-text", text: parsedFix.sentence })
            : null,
          parsedFix.command ? commandBox(parsedFix.command) : null,
        )
      : null;
  return el(
    "div",
    { class: "row" },
    mark(doctorMarkState(row.status)),
    el(
      "div",
      { class: "row-main" },
      el("span", { class: "row-title", text: row.title || row.id || "Check" }),
      row.detail ? el("span", { class: "row-meta", text: row.detail }) : null,
      action || fixNode,
    ),
    el("div", { class: "row-end" }, chip(doctorStatusLabel(row.status), doctorChipKind(row.status))),
  );
}

function buildDoctorPanel(doctorReport) {
  const rows = Array.isArray(doctorReport && doctorReport.rows) ? doctorReport.rows : [];
  const p = panel("Health checks", { count: rows.length || undefined });

  if (!rows.length) {
    p.body.append(empty("No health checks returned"));
    return p.el;
  }

  // What needs attention stays open. The rest is one line until someone wants the details.
  const fine = rows.filter((row) => doctorMarkState(row.status) === "ok");
  const skipped = rows.filter((row) => String(row.status).toLowerCase() === "skip");
  const open = rows.filter((row) => !fine.includes(row) && !skipped.includes(row));
  if (open.length) p.body.append(el("div", { class: "rows" }, open.map((row) => doctorRow(row))));
  if (fine.length) {
    const count = fine.length + (fine.length === 1 ? " check is" : " checks are") + " fine";
    p.body.append(el("details", { class: "doctor-fine", id: "computer-checks-fine" },
      el("summary", {}, mark("ok"), el("span", { text: open.length ? count : "Everything works. All " + count + "." })),
      el("div", { class: "rows" }, fine.map((row) => doctorRow(row)))));
  }
  if (skipped.length) {
    p.body.append(el("details", { class: "doctor-fine", id: "computer-checks-skipped" },
      el("summary", {}, mark("idle"), el("span", { text: skipped.length + " skipped. They are for things you do not use here." })),
      el("div", { class: "rows" }, skipped.map((row) => doctorRow(row)))));
  }
  return p.el;
}

function buildServersPanel(serversReport) {
  const endpoints = Array.isArray(serversReport && serversReport.endpoints) ? serversReport.endpoints : [];
  const hints = Array.isArray(serversReport && serversReport.hints) ? serversReport.hints : [];
  const p = panel("Running model servers", { count: endpoints.length });

  if (!endpoints.length) {
    p.body.append(empty("No local model servers running"));
  } else {
    const list = el("div", { class: "rows" });
    for (const ep of endpoints) {
      const models = Array.isArray(ep.models) ? ep.models : [];
      const modelChips = el("div", { class: "server-models" });
      for (const m of models) {
        const label = m.id + (m.loaded ? " (loaded)" : "");
        modelChips.append(chip(label, m.loaded ? "ok" : ""));
      }

      const authText =
        ep.auth && ep.auth !== "none" ? " · Requires sign-in" : "";

      list.append(
        el(
          "div",
          { class: "row" },
          mark("ok"),
          el(
            "div",
            { class: "row-main" },
            el("span", { class: "row-title", text: ep.label || ep.kind || "Model server" }),
            el("span", { class: "row-meta", text: (ep.base || "") + authText }),
            models.length ? modelChips : null,
          ),
          el(
            "div",
            { class: "row-end" },
            chip(models.length === 1 ? "1 model" : models.length + " models"),
          ),
        ),
      );
    }
    p.body.append(list);
  }

  if (hints.length) {
    const notes = el("div", { class: "local-notes" });
    for (const h of hints) {
      if (h && h.text) notes.append(el("p", { text: h.text }));
    }
    p.body.append(notes);
  }

  return p.el;
}

export function renderComputer(root, { loading, refreshing, error, hardware, doctor, servers, onCheckAgain }) {
  clear(root);

  const checkedAt =
    (doctor && doctor.checked_at) ||
    (hardware && hardware.checked_at) ||
    (servers && servers.checked_at) ||
    "";

  const checkBtn = el("button", {
    class: "btn sm primary",
    type: "button",
    id: "computer-check-again",
    disabled: Boolean(loading || refreshing),
    text: refreshing ? "Checking…" : "Check again",
    on: { click: onCheckAgain },
  });

  const page = el(
    "div",
    { class: "view" },
    el(
      "div",
      { class: "page-head" },
      el(
        "div",
        { class: "page-head-main" },
        el("h1", { class: "title", text: "This computer", tabindex: -1 }),
        el("p", {
          class: "lede",
          text: "What this computer has, whether everything Eva needs works, and which model servers run here.",
        }),
        checkedAt
          ? el("p", { class: "checked-stamp", text: "Last checked " + formatDateTime(checkedAt) })
          : null,
      ),
      el("div", { class: "actions" }, checkBtn),
    ),
  );

  if (loading && !hardware && !doctor && !servers) {
    const loadPanel = panel("Checking this computer");
    loadPanel.body.append(skeleton(5, "computer checks"));
    page.append(loadPanel.el);
    root.append(page);
    return;
  }

  if (error) {
    page.append(
      notice("danger", error, {
        title: "Could not check this computer",
        actions: [
          el("button", {
            class: "btn sm primary",
            type: "button",
            text: "Try again",
            on: { click: onCheckAgain },
          }),
        ],
      }),
    );
  }

  if (hardware) page.append(buildHardwarePanel(hardware));
  if (doctor) page.append(buildDoctorPanel(doctor));
  if (servers) page.append(buildServersPanel(servers));

  root.append(page);
}
