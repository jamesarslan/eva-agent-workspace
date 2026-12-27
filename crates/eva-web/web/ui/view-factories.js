// Code Factories view: list, guided creation wizard, and interactive SVG pipeline node view.

import { clear, el, formatClockTime, formatDateTime, formatDuration } from "./dom.js";
import { currentSessionRevision, fetchLocalPresets } from "./api.js";
import { chip, commandBox, customSelect, errorWithCommand, factoryLevelBlock, icon, notice, panel, skeleton, tabBar } from "./components.js";
import { openFolderPickerDialog } from "./folder-picker.js";
import { batchSnapshot, withTaskList } from "./factory-batch.js";
import { detectSecrets, guardSavedText } from "./secrets.js";
import { handleTemplateCommand, withTemplates } from "./template-picker.js";
import { mountEmbeddedWatch, stopWatch } from "./view-watch.js";

const LOOPBACK_EXAMPLE_URL = "http" + "://127.0.0.1:4173/";

/** Parse and validate newline-separated loopback-only browser URLs for factory proof checking. */
export function parseLoopbackBrowserUrls(raw) {
  const lines = String(raw || "")
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter(Boolean);
  const urls = [];
  for (const line of lines) {
    let parsed;
    try {
      parsed = new URL(line);
    } catch (_err) {
      return {
        ok: false,
        urls: [],
        error: "Browser URLs must be valid local loopback addresses (for example, " + LOOPBACK_EXAMPLE_URL + ").",
      };
    }
    if (parsed.protocol !== "http:" && parsed.protocol !== "https:") {
      return {
        ok: false,
        urls: [],
        error: "Browser URLs must use HTTP or HTTPS on a loopback address.",
      };
    }
    if (parsed.username || parsed.password) {
      return {
        ok: false,
        urls: [],
        error: "Browser URLs must not include embedded credentials.",
      };
    }
    const host = parsed.hostname.toLowerCase();
    const isLoopback = host === "127.0.0.1" || host === "localhost" || host === "::1" || host === "[::1]";
    if (!isLoopback) {
      return {
        ok: false,
        urls: [],
        error: "Browser URLs must point to a local loopback address (127.0.0.1, localhost, or [::1]).",
      };
    }
    urls.push(line);
  }
  return { ok: true, urls, error: "" };
}

/** Parse newline- or comma-separated protected path globs for factory proof checking. */
export function parseProtectedPaths(raw) {
  return String(raw || "")
    .split(/[\r\n,]+/)
    .map((part) => part.trim())
    .filter(Boolean);
}

/** Normalize proof status to one of verified, unproven, or failed. */
export function normalizeProofStatus(raw) {
  const clean = String(raw || "").trim().toLowerCase();
  if (clean === "verified") return "verified";
  if (clean === "failed") return "failed";
  return "unproven";
}

function buildProjectQuickPickChips(projects, idPrefix, onPick) {
  // Both factory endpoints take a path on this computer. A matching path on
  // a paired computer is a different project and cannot be selected here.
  const shown = (Array.isArray(projects) ? projects : []).filter(
    p => p?.folder && p.shown !== false && (!p.machine || p.machine === "local"),
  );
  if (!shown.length) return null;
  const choices = shown.map((p, idx) => el("button", {
    class: "factory-project-chip", type: "button", id: idPrefix + "-project-chip-" + idx,
    title: p.folder,
    attrs: {
      "data-project-folder": p.folder,
      "data-project-id": p.id || "",
      "aria-label": "Use project folder " + (p.name || p.folder),
    },
    on: { click: () => onPick(p.folder) },
  }, icon("folder"), el("span", { text: p.name || p.folder })));
  return el("div", {
    class: "factory-project-chips", id: idPrefix + "-project-chips",
    attrs: { role: "group", "aria-label": "Local projects" },
  }, choices.slice(0, 3), choices.length > 3
    ? el("details", { class: "factory-project-more" },
        el("summary", {}, "More projects", icon("chevron")), choices.slice(3))
    : null);
}

function levelLabel(raw) {
  const key = String(raw || "guarded").toLowerCase();
  if (key === "autonomous") return "Autonomous";
  if (key === "assisted") return "Assisted";
  return "Guarded";
}

function levelChipKind(raw) {
  const key = String(raw || "guarded").toLowerCase();
  if (key === "autonomous") return "warn";
  if (key === "assisted") return "accent";
  return "";
}

// Hints under a level picker for levels the computer's safety level does not allow yet.
function blockedLevelHints(workLevel, levelIds) {
  const nodes = [];
  for (const id of levelIds) {
    const block = factoryLevelBlock(workLevel, id);
    if (!block) continue;
    nodes.push(
      el(
        "div",
        { class: "factory-level-blocked", attrs: { "data-level-blocked": id } },
        el("p", { class: "field-hint", text: levelLabel(id) + " needs " + block.needsTitle + "." }),
        block.command ? commandBox(block.command) : null,
      ),
    );
  }
  return nodes;
}

function levelNote(text, id) {
  const clean = typeof text === "string" ? text.trim() : "";
  if (!clean) return null;
  return el("p", { class: "factory-level-note", id, text: clean });
}

function getSvgNamespace() {
  const existing = document.querySelector("svg");
  return existing ? existing.namespaceURI : null;
}

function svgEl(ns, tag, attrs = {}, text = "") {
  const node = ns ? document.createElementNS(ns, tag) : document.createElement(tag);
  for (const [k, v] of Object.entries(attrs)) {
    if (v !== undefined && v !== null) {
      node.setAttribute(k, String(v));
    }
  }
  if (text) node.textContent = text;
  return node;
}

// The daemon sends strings. Older preview hosts wrapped each command in an object.
export function factoryCheckCommands(rows) {
  return (Array.isArray(rows) ? rows : [])
    .map((row) => typeof row === "string" ? row : row?.command)
    .filter((command) => typeof command === "string" && command.trim() && !/^git\s+status(?:\s+--?[\w-]+)*$/i.test(command.trim()));
}

function folderPlan(wizard, onField) {
  const plan = wizard.planResult;
  const checks = factoryCheckCommands(plan.suggested_checks);
  const optional = factoryCheckCommands(plan.optional_checks);
  const evidence = Array.isArray(plan.check_evidence) ? plan.check_evidence : [];
  const card = el(
    "div",
    { class: "factory-blueprint-card", id: "factory-blueprint-card" },
    el("div", { class: "factory-blueprint-title", text: "Checks from this folder" }),
    plan.context_summary ? el("p", { class: "factory-blueprint-summary", text: plan.context_summary }) : null,
    checks.length
      ? el("code", { class: "factory-folder-code", text: checks.join(" && ") })
      : notice("warn", "Choose a check or enter a command in the next step that fails when something breaks."),
    evidence.length ? el("p", { class: "field-hint", text: "From " + evidence.join(", ") }) : null,
  );
  if (optional.length) {
    const chosen = String(wizard.checkCommand || "").split(" && ");
    card.append(el("p", { class: "field-hint", text: "Optional checks may need additional tools. Review the commands before running them." }));
    card.append(el("div", { class: "actions" }, optional.map((command) => {
      const checked = chosen.includes(command);
      return el("button", {
        type: "button", class: "btn sm",
        text: (checked ? "Remove " : "Add ") + command,
        attrs: { "aria-pressed": String(checked) },
        on: { click: () => onField("checkCommand", (checked
          ? chosen.filter((entry) => entry !== command)
          : [...chosen, command]).filter(Boolean).join(" && ")) },
      });
    })));
  }
  return card;
}

function buildLookFindings(look) {
  const grid = el("div", { class: "factory-look-grid", id: "factory-look-findings" });

  const langs = Array.isArray(look.languages) ? look.languages : [];
  const langText = langs.length
    ? langs.map((l) => l.name + " (" + l.files + (l.files === 1 ? " file)" : " files)")).join(", ")
    : "No languages detected";
  grid.append(
    el(
      "div",
      { class: "factory-look-card" },
      el("div", { class: "factory-look-label", text: "Languages" }),
      el("div", { class: "factory-look-value", text: langText }),
    ),
  );

  const git = look.git || {};
  let gitText = "Not a Git repository";
  if (git.is_repo) {
    const branch = git.branch || "detached";
    const clean = git.clean ?? (typeof git.dirty === "boolean" ? !git.dirty : null);
    const cleanliness = clean == null ? "status unknown" : clean ? "clean working tree" : "uncommitted changes";
    gitText = "Branch " + branch + " · " + cleanliness;
    const remote = git.remote_hosts?.[0] || git.remote_host;
    if (remote) gitText += " · " + remote;
  }
  grid.append(
    el(
      "div",
      { class: "factory-look-card" },
      el("div", { class: "factory-look-label", text: "Git state" }),
      el("div", { class: "factory-look-value", text: gitText }),
    ),
  );

  const rules = Array.isArray(look.agent_rules) ? look.agent_rules : [];
  const rulesText = rules.length
    ? rules.map((r) => r.path + (r.tool ? " (" + r.tool + ")" : "")).join(", ")
    : "No rules files found";
  grid.append(
    el(
      "div",
      { class: "factory-look-card" },
      el("div", { class: "factory-look-label", text: "Rules files" }),
      el("div", { class: "factory-look-value", text: rulesText }),
    ),
  );

  const checks = factoryCheckCommands(look.proposed_check?.commands);
  const checksText = checks.length ? checks.join(" && ") : "No project check found";
  grid.append(
    el(
      "div",
      { class: "factory-look-card" },
      el("div", { class: "factory-look-label", text: "Proposed checks" }),
      el("div", { class: "factory-look-value", text: checksText }),
    ),
  );

  const wrap = el("div", { class: "factory-wizard-form" }, grid);
  const risks = Array.isArray(look.risks) ? look.risks : [];
  if (risks.length) {
    wrap.append(
      notice(
        "warn",
        risks.map((r) => r.summary || r.kind).join(" · "),
        { title: "Things to keep in mind" },
      ),
    );
  }
  return wrap;
}

// Match the existing Change level suggestions. Keep an empty edit empty so
// a missing limit can never turn back into a default during review.
const runLimits = [
  { field: "minutes_per_run", label: "Minutes per run", initial: 20, max: 240 },
  { field: "runs_at_once", label: "Runs at once", initial: 1, max: 10 },
  { field: "runs_per_day", label: "Runs per day", initial: 5, max: 100 },
];

const ompPrefix = "omp-preset:";
const workerPresets = new WeakMap();

// Model accounts, synthetic defaults and other agents can also appear in
// this response. Only offer an unambiguous name from OMP's own config.
function savedOmpNames(report) {
  const omp = report?.omp;
  if (omp?.installed !== true || omp.supports_preset !== true || omp.config_found !== true ||
      !Array.isArray(omp.presets) || !Array.isArray(report.presets)) return [];
  const unique = rows => {
    const names = new Map();
    for (const row of rows) {
      if (typeof row?.name === "string") names.set(row.name, names.has(row.name) ? null : row);
    }
    return names;
  };
  const profiles = unique(report.presets.filter(row => row?.harness === "omp"));
  const names = [];
  for (const [name, entry] of unique(omp.presets)) {
    const row = profiles.get(name);
    if (entry && row?.source === "omp_config" && row.id === "omp:" + name && row.ready === true &&
        /^[A-Za-z0-9][A-Za-z0-9_.-]{0,95}$/.test(name) && !detectSecrets(name).length) names.push(name);
  }
  return names;
}

function workerField(wizard, props) {
  const hint = el("p", { class: "field-hint", id: "factory-worker-hint" });
  const input = el("input", {
    id: "factory-wizard-worker", type: "text", value: wizard.worker ?? "auto",
    attrs: { placeholder: "auto", autocomplete: "off", autocapitalize: "none", spellcheck: "false",
      "aria-describedby": hint.id },
    on: { input: () => { updateHint(); props.onWizardField("worker", input.value); } },
  });
  function updateHint() {
    hint.textContent = input.value.trim().startsWith(ompPrefix)
      ? "Review and approve this preset before saving. OMP keeps its own permission checks."
      : "Leave auto for Eva to choose.";
  }
  updateHint();
  const controls = el("div", { class: "factory-inline-row" }, input);
  // Starting a new step refreshes the names. An in-step redraw must never
  // repeat a slow probe or replace an in-progress manual edit.
  const session = currentSessionRevision();
  if (workerPresets.get(wizard)?.session !== session) {
    workerPresets.set(wizard, { session, names: fetchLocalPresets().then(savedOmpNames).catch(() => []) });
  }
  workerPresets.get(wizard).names.then(names => {
    const current = () => controls.isConnected && currentSessionRevision() === session;
    if (!current() || !names.length) return;
    const selected = () => names.find(name => input.value === ompPrefix + name) || "";
    const picker = customSelect({
      id: "factory-wizard-omp", ariaLabel: "Use a saved OMP preset", compact: true, align: "right",
      value: selected(),
      options: [{ value: "", label: "OMP presets", disabled: true },
        ...names.map(name => ({ value: name, label: name, shortLabel: "OMP presets" }))],
      onChange: name => {
        if (!current() || !names.includes(name)) return;
        input.value = ompPrefix + name;
        input.dispatchEvent(new Event("input", { bubbles: true }));
      },
    });
    input.addEventListener("input", () => {
      const value = selected();
      if (value !== picker.getValue()) picker.setValue(value);
    });
    controls.append(picker);
  });
  return el("div", { class: "field" }, el("label", { attrs: { for: input.id }, text: "Worker profile" }), controls, hint);
}

export function factoryWizardLimits(wizard) {
  const limits = {};
  for (const { field, initial, max } of runLimits) {
    const n = Number(wizard[field] ?? initial);
    if (!Number.isInteger(n) || n < 1 || n > max) return null;
    limits[field] = n;
  }
  return limits;
}

export function matchesFactoryReview(wizard, prepared) {
  const recipe = prepared?.recipe;
  const worker = String(wizard.worker || "").trim() || "auto";
  if ((worker.startsWith(ompPrefix) || String(recipe?.worker).startsWith(ompPrefix)) &&
      recipe?.worker !== worker) return false;
  if (wizard.level !== "autonomous") return !prepared?.autonomous && recipe?.level !== "autonomous";
  const limits = factoryWizardLimits(wizard);
  return prepared?.autonomous === true && recipe?.level === "autonomous" &&
    recipe.name === wizard.name.trim() && recipe.deliver?.mode === "branch" &&
    recipe.worker === worker && Boolean(limits) &&
    runLimits.every(({ field }) => limits[field] === recipe.limits?.[field]);
}

function buildWizard(props) {
  const { wizard, uiLevel, workLevel } = props;
  const p = panel("New factory", {
    id: "factory-wizard",
    actions: [
      el("button", {
        class: "btn sm quiet",
        type: "button",
        id: "factory-wizard-close",
        text: "Close",
        on: { click: () => props.onCloseWizard() },
      }),
    ],
  });

  const stepNum = wizard.step || 1;
  p.el.dataset.step = String(stepNum);
  const steps = ["Choose a folder", "Purpose and checks", "Run settings", "Review and confirm"];
  if (stepNum <= steps.length) {
    p.body.append(el("p", { class: "factory-wizard-steps", attrs: { "aria-current": "step" } },
      el("span", { text: "Step " + stepNum + " of " + steps.length }), steps[stepNum - 1]));
  }

  if (stepNum === 1) {
    const form = el("form", {
      class: "factory-wizard-form",
      on: {
        submit: (ev) => {
          ev.preventDefault();
          props.onLook(folderInput.value);
        },
      },
    });
    const nextPurposeBtn = el("button", {
      class: "btn primary",
      type: "button",
      id: "factory-wizard-next-purpose",
      text: "Continue",
      disabled: !String(wizard.folder || "").trim(),
      on: { click: () => props.onWizardStep(2) },
    });
    const folderInput = el("input", {
      id: "factory-wizard-folder",
      type: "text",
      value: wizard.folder || "",
      attrs: {
        placeholder: "/home/user/demo-repo",
        autocomplete: "off",
      },
      on: {
        input: (ev) => {
          nextPurposeBtn.disabled = !String(ev.target.value || "").trim();
          props.onWizardField("folder", ev.target.value);
        },
      },
    });
    const pickWizardFolder = (path) => {
      if (props.onPickWizardFolder) props.onPickWizardFolder(path);
      else props.onWizardField("folder", path);
    };
    const browseBtn = el("button", {
      class: "btn",
      type: "button",
      id: "factory-wizard-browse",
      text: "Browse folders",
      on: {
        click: () =>
          openFolderPickerDialog({
            purpose: "factory", title: "Choose a factory folder",
            startPath: folderInput.value,
            confirmLabel: "Use this folder",
            projects: props.projects || [],
            onPick: pickWizardFolder,
          }),
      },
    });
    const lookBtn = el("button", {
      class: "btn",
      type: "submit",
      id: "factory-wizard-look-btn",
      text: wizard.lookLoading ? "Inspecting…" : "Inspect folder",
      attrs: { disabled: wizard.lookLoading ? "" : null },
    });
    const projects = buildProjectQuickPickChips(props.projects, "factory-wizard", pickWizardFolder);
    if (projects) form.append(projects);
    form.append(
      el(
        "div",
        { class: "field" },
        el("label", { attrs: { for: "factory-wizard-folder" }, text: "Folder on this computer" }),
        el(
          "div",
          { class: "factory-inline-row" },
          folderInput,
          browseBtn,
        ),
        el("p", {
          class: "field-hint",
          text: "Inspect the folder to find languages, Git status and suggested checks. Eva only reads files at this step.",
        }),
      ),
    );
    if (wizard.lookError) form.append(notice("danger", wizard.lookError));
    if (wizard.lookResult) form.append(buildLookFindings(wizard.lookResult));
    form.append(el("div", { class: "actions" }, lookBtn, nextPurposeBtn));
    p.body.append(form);
  } else if (stepNum === 2) {
    const plannerRoutes = Array.isArray(props.plannerRoutes) ? props.plannerRoutes : [];
    const plannerOptions = [
      { value: "", label: "No preference" },
      ...plannerRoutes.map((route) => ({
        value: route.id || route.label || "",
        label: route.label || route.id || "Model route",
        subtitle: route.provider ? String(route.provider) : "",
      })),
    ];
    const plannerSelect = customSelect({
      id: "factory-wizard-planner",
      ariaLabel: "Saved model preference",
      value: wizard.plannerModel || "",
      options: plannerOptions,
      onChange: (val) => props.onWizardField("plannerModel", val),
    });

    const purposeInput = el("textarea", {
      id: "factory-wizard-purpose",
      class: "factory-proof-textarea",
      rows: 3,
      value: wizard.purpose || "",
      attrs: {
        placeholder: "For example, fix checkout bugs and keep the payment tests passing.",
        autocomplete: "off",
      },
      on: { input: (ev) => props.onWizardField("purpose", ev.target.value) },
    });
    const purposeGuard = guardSavedText(purposeInput);

    const purposeForm = el(
      "form",
      {
        class: "factory-wizard-form",
        id: "factory-wizard-purpose-form",
        on: {
          submit: (ev) => {
            ev.preventDefault();
            if (purposeGuard.valid()) props.onPlan();
          },
        },
      },
      el(
        "div",
        { class: "factory-wizard-context" },
        el("span", { class: "factory-wizard-context-label", text: "Target folder" }),
        el("code", { class: "factory-folder-code", text: wizard.folder || "(none)" }),
      ),
      el(
        "div",
        { class: "field" },
        el("label", { attrs: { for: "factory-wizard-purpose" }, text: "What should this factory do? (optional)" }),
        purposeInput,
        purposeGuard.warning,
      ),
      el(
        "div",
        { class: "field" },
        el("label", { attrs: { for: "factory-wizard-planner" }, text: "Model preference (optional)" }),
        plannerSelect,
        el("p", {
          class: "field-hint",
          text: "Eva saves this as a note. Checks come from local files and no model is called.",
        }),
      ),
      wizard.planError ? notice("danger", wizard.planError) : null,
      wizard.planResult ? folderPlan(wizard, props.onWizardField) : null,
      el(
        "div",
        { class: "actions" },
        el("button", {
          class: "btn",
          type: "button",
          id: "factory-wizard-back-folder",
          text: "Back",
          on: { click: () => props.onWizardStep(1) },
        }),
        el("button", {
          class: "btn",
          type: "submit",
          id: "factory-wizard-plan-btn",
          text: wizard.planLoading ? "Reading project files…" : "Suggest checks",
          attrs: { disabled: wizard.planLoading ? "" : null },
        }),
        el("button", {
          class: "btn primary",
          type: "button",
          id: "factory-wizard-next-exec",
          text: "Continue",
          disabled: wizard.planLoading,
          on: { click: () => { if (purposeGuard.valid()) props.onWizardStep(3); } },
        }),
      ),
    );
    p.body.append(purposeForm);
  } else if (stepNum === 3) {
    const prepForm = el("form", {
      class: "factory-wizard-form",
      id: "factory-wizard-prepare-form",
      on: {
        submit: (ev) => {
          ev.preventDefault();
          if (prepGuard.valid()) props.onPrepare();
        },
      },
    });

    const nameInput = el("input", {
      id: "factory-wizard-name",
      type: "text",
      value: wizard.name || "",
      attrs: { placeholder: "demo-app", autocomplete: "off" },
      on: { input: (ev) => props.onWizardField("name", ev.target.value) },
    });
    const checkInput = el("input", {
      id: "factory-wizard-check",
      type: "text",
      value: wizard.checkCommand || "",
      attrs: { placeholder: "cargo test", autocomplete: "off" },
      on: { input: (ev) => props.onWizardField("checkCommand", ev.target.value) },
    });
    const rulesInput = el("input", {
      id: "factory-wizard-rules",
      type: "text",
      value: wizard.rulesFile || "",
      attrs: { placeholder: "AGENTS.md (optional)", autocomplete: "off" },
      on: { input: (ev) => props.onWizardField("rulesFile", ev.target.value) },
    });
    const wizardLevelIds = uiLevel === "build" ? ["guarded", "assisted", "autonomous"] : ["guarded", "assisted"];
    const wizardLevelText = {
      guarded: "Guarded (pause for approval before edits)",
      assisted: "Assisted (build and check on a branch)",
      autonomous: "Autonomous (requires limits and name confirmation)",
    };
    const levelSelect = customSelect({
      id: "factory-wizard-level",
      ariaLabel: "Level",
      value: wizard.level || "guarded",
      options: wizardLevelIds.map((id) => {
        const block = factoryLevelBlock(workLevel, id);
        return {
          value: id,
          label: wizardLevelText[id] + (block ? " — needs " + block.needsTitle : ""),
          disabled: Boolean(block),
        };
      }),
      onChange: (val) => props.onWizardField("level", val),
    });
    const wizardBlockedHints = blockedLevelHints(workLevel, wizardLevelIds);

    prepForm.append(
      el(
        "div",
        { class: "factory-form-grid" },
        el(
          "div",
          { class: "field" },
          el("label", { attrs: { for: "factory-wizard-name" }, text: "Factory name" }),
          nameInput,
        ),
        el(
          "div",
          { class: "field" },
          el("label", { attrs: { for: "factory-wizard-check" }, text: "Check command" }),
          checkInput,
          el("p", { class: "field-hint", text: "Use a command that fails when the project breaks. Eva waits for your approval." }),
        ),
        el(
          "div",
          { class: "field" },
          el("label", { attrs: { for: "factory-wizard-rules" }, text: "Rules file (optional)" }),
          rulesInput,
        ),
        workerField(wizard, props),
        el(
          "div",
          { class: "field" },
          el("label", { attrs: { for: "factory-wizard-level" }, text: "Approval level" }),
          levelSelect,
        ),
      ),
    );
    if (wizardBlockedHints.length) {
      prepForm.append(el("div", { class: "factory-level-blocked-list" }, wizardBlockedHints));
    }
    if (wizard.level === "autonomous" && uiLevel === "build") {
      prepForm.append(el("fieldset", { class: "factory-proof-fieldset", id: "factory-wizard-limits" },
        el("legend", { class: "factory-proof-legend", text: "Autonomous limits" }),
        el("div", { class: "factory-limits-grid" }, runLimits.map(({ field, label, initial, max }) => {
          const id = "factory-wizard-" + field.replaceAll("_", "-");
          return el("div", { class: "field" },
            el("label", { attrs: { for: id }, text: label }),
            el("input", { id, type: "number", value: String(wizard[field] ?? initial),
              attrs: { min: "1", max: String(max), step: "1", required: "", inputmode: "numeric" },
              on: { input: event => props.onWizardField(field, event.target.value) } }));
        })),
        el("p", { class: "field-hint", text:
          "Adjust these limits for this factory. Lists run one task at a time and need at least two runs left today. Provider costs can vary." })));
    }

    const requireArtifactsCheck = el("input", {
      id: "factory-proof-require-artifacts",
      type: "checkbox",
      checked: Boolean(wizard.proofRequireArtifacts),
      on: { change: (ev) => props.onWizardField("proofRequireArtifacts", Boolean(ev.target.checked)) },
    });
    const freshVerifierCheck = el("input", {
      id: "factory-proof-fresh-verifier",
      type: "checkbox",
      checked: Boolean(wizard.proofFreshVerifier),
      on: { change: (ev) => props.onWizardField("proofFreshVerifier", Boolean(ev.target.checked)) },
    });
    const browserUrlsInput = el("textarea", {
      id: "factory-proof-browser-urls",
      class: "factory-proof-textarea",
      rows: 2,
      value: wizard.proofBrowserUrls || "",
      attrs: {
        placeholder: LOOPBACK_EXAMPLE_URL,
        autocomplete: "off",
        spellcheck: "false",
      },
      on: { input: (ev) => props.onWizardField("proofBrowserUrls", ev.target.value) },
    });
    const protectedPathsInput = el("textarea", {
      id: "factory-proof-protected-paths",
      class: "factory-proof-textarea",
      rows: 2,
      value: wizard.proofProtectedPaths || "",
      attrs: {
        placeholder: "tests/**\nCargo.lock",
        autocomplete: "off",
        spellcheck: "false",
      },
      on: { input: (ev) => props.onWizardField("proofProtectedPaths", ev.target.value) },
    });
    const prepGuard = guardSavedText(checkInput, browserUrlsInput, prepForm.querySelector("#factory-wizard-worker"));
    prepForm.append(prepGuard.warning);

    prepForm.append(
      el(
        "fieldset",
        { class: "factory-proof-fieldset", id: "factory-wizard-proof-options" },
        el("legend", { class: "factory-proof-legend", text: "Proof checking" }),
        el("p", {
          class: "field-hint",
          text: "Record checks and changes for each commit. A run stays unproven if required evidence is missing.",
        }),
        el(
          "div",
          { class: "factory-proof-checks" },
          el(
            "label",
            { class: "factory-checkbox-label", attrs: { for: "factory-proof-require-artifacts" } },
            requireArtifactsCheck,
            el("span", { text: "Require proof artifacts" }),
          ),
          el(
            "label",
            { class: "factory-checkbox-label", attrs: { for: "factory-proof-fresh-verifier" } },
            freshVerifierCheck,
            el("span", { text: "Fresh-context verifier" }),
          ),
        ),
        el(
          "div",
          { class: "factory-form-grid" },
          el(
            "div",
            { class: "field" },
            el("label", { attrs: { for: "factory-proof-browser-urls" }, text: "Browser URLs (loopback only, one per line)" }),
            browserUrlsInput,
            el("p", { class: "field-hint", text: "Optional. Only local loopback addresses (127.0.0.1, localhost, or [::1]) are accepted." }),
          ),
          el(
            "div",
            { class: "field" },
            el("label", { attrs: { for: "factory-proof-protected-paths" }, text: "Protected paths (one per line)" }),
            protectedPathsInput,
            el("p", { class: "field-hint", text: "Optional files or globs that cannot be changed without failing the proof check." }),
          ),
        ),
      ),
    );

    if (wizard.prepareError) {
      prepForm.append(errorWithCommand(wizard.prepareError, wizard.prepareErrorCommand));
    }

    prepForm.append(
      el(
        "div",
        { class: "actions" },
        el("button", {
          class: "btn",
          type: "button",
          id: "factory-wizard-back-purpose",
          text: "Back",
          on: { click: () => props.onWizardStep(2) },
        }),
        el("button", {
          class: "btn primary",
          type: "submit",
          id: "factory-wizard-prepare-btn",
          text: wizard.prepareLoading ? "Preparing…" : "Review setup",
          attrs: { disabled: wizard.prepareLoading ? "" : null },
        }),
      ),
    );
    p.body.append(prepForm);
  } else if (stepNum === 4 && wizard.prepareResult) {
    const prep = wizard.prepareResult;
    const recipe = prep.recipe || {};
    const checksToRun = Array.isArray(prep.checks_to_run) ? prep.checks_to_run : recipe.checks || [];
    const reviewGrid = el(
      "div",
      { class: "factory-look-grid", id: "factory-prepare-review" },
      el(
        "div",
        { class: "factory-look-card" },
        el("div", { class: "factory-look-label", text: "Factory name" }),
        el("div", { class: "factory-look-value", text: recipe.name || wizard.name }),
      ),
      el(
        "div",
        { class: "factory-look-card" },
        el("div", { class: "factory-look-label", text: "Folder" }),
        el("div", { class: "factory-look-value", text: prep.folder || recipe.folder || wizard.folder }),
      ),
      el(
        "div",
        { class: "factory-look-card" },
        el("div", { class: "factory-look-label", text: "Check command" }),
        el("code", { class: "factory-look-value", id: "factory-review-command", text: checksToRun.join(" && ") || "None" }),
      ),
      el(
        "div",
        { class: "factory-look-card" },
        el("div", { class: "factory-look-label", text: "Rules file" }),
        el("div", { class: "factory-look-value", text: recipe.rules_file || wizard.rulesFile || "None" }),
      ),
      el(
        "div",
        { class: "factory-look-card" },
        el("div", { class: "factory-look-label", text: "Worker" }),
        el("div", { class: "factory-look-value", text: recipe.worker || wizard.worker || "auto" }),
      ),
      el(
        "div",
        { class: "factory-look-card" },
        el("div", { class: "factory-look-label", text: "Level" }),
        el("div", { class: "factory-look-value", text: levelLabel(recipe.level || wizard.level) }),
      ),
    );
    if (prep.autonomous) {
      const limits = recipe.limits;
      reviewGrid.append(el("div", { class: "factory-look-card", id: "factory-review-limits" },
        el("div", { class: "factory-look-label", text: "Autonomous limits" }),
        el("div", { class: "factory-look-value", text: limits.minutes_per_run + " min per run · " +
          limits.runs_at_once + " at once · " + limits.runs_per_day + " per day" })));
    }
    const reviewPurpose = recipe.purpose || wizard.purpose;
    if (reviewPurpose) {
      reviewGrid.append(
        el(
          "div",
          { class: "factory-look-card" },
          el("div", { class: "factory-look-label", text: "Purpose" }),
          el("div", { class: "factory-look-value", text: reviewPurpose }),
        ),
      );
    }
    const reviewPlanner = recipe.planner_model || wizard.plannerModel;
    if (reviewPlanner) {
      reviewGrid.append(
        el(
          "div",
          { class: "factory-look-card" },
          el("div", { class: "factory-look-label", text: "Saved model preference" }),
          el("div", { class: "factory-look-value", text: reviewPlanner }),
        ),
      );
    }
    const proofCfg = recipe.proof && typeof recipe.proof === "object" ? recipe.proof : null;
    const proofBits = [];
    if (proofCfg && proofCfg.require_artifacts) proofBits.push("Require proof artifacts");
    else if (!proofCfg && wizard.proofRequireArtifacts) proofBits.push("Require proof artifacts");
    if (proofCfg && proofCfg.fresh_verifier) proofBits.push("Fresh-context verifier");
    else if (!proofCfg && wizard.proofFreshVerifier) proofBits.push("Fresh-context verifier");
    const reviewUrls = proofCfg && Array.isArray(proofCfg.browser_urls)
      ? proofCfg.browser_urls
      : parseLoopbackBrowserUrls(wizard.proofBrowserUrls).urls;
    if (reviewUrls.length) proofBits.push(reviewUrls.length + " browser URL" + (reviewUrls.length === 1 ? "" : "s"));
    const reviewProtected = proofCfg && Array.isArray(proofCfg.protected_paths)
      ? proofCfg.protected_paths
      : parseProtectedPaths(wizard.proofProtectedPaths);
    if (reviewProtected.length) {
      proofBits.push(reviewProtected.length + " protected path" + (reviewProtected.length === 1 ? "" : "s"));
    }
    if (proofBits.length) {
      reviewGrid.append(
        el(
          "div",
          { class: "factory-look-card" },
          el("div", { class: "factory-look-label", text: "Proof checking" }),
          el("div", { class: "factory-look-value", text: proofBits.join(" · ") }),
        ),
      );
    }

    const trustCheckbox = el("input", {
      id: "factory-wizard-trust",
      type: "checkbox",
      attrs: { checked: wizard.trustConfirmed ? "" : null },
      on: {
        change: (ev) => props.onWizardField("trustConfirmed", Boolean(ev.target.checked)),
      },
    });

    const confirmForm = el(
      "form",
      {
        class: "factory-wizard-form",
        on: {
          submit: (ev) => {
            ev.preventDefault();
            props.onConfirm();
          },
        },
      },
      reviewGrid,
      notice(
        "info",
        "Review the folder and check command above. Eva will run the check command once to prove it passes before saving this factory.",
        { title: "Folder trust required" },
      ),
      el(
        "label",
        { class: "factory-checkbox-label", attrs: { for: "factory-wizard-trust" } },
        trustCheckbox,
        el("span", {
          text:
            "I trust " +
            (prep.folder || recipe.folder || wizard.folder) +
            " and allow Eva to run the check command shown above." +
            (String(recipe.worker).startsWith(ompPrefix)
              ? " I approve OMP preset “" + recipe.worker.slice(ompPrefix.length) + "” for this factory." : ""),
        }),
      ),
    );

    if (wizard.confirmError) {
      confirmForm.append(
        errorWithCommand(wizard.confirmError, wizard.confirmErrorCommand, {
          title: wizard.confirmErrorCode === "checks_failed" ? "Baseline check failed" : "Could not save factory",
        }),
      );
      if (wizard.confirmFailedCommand || wizard.confirmOutputTail) {
        const lines = [];
        if (wizard.confirmFailedCommand) lines.push("$ " + wizard.confirmFailedCommand);
        if (wizard.confirmOutputTail) lines.push(wizard.confirmOutputTail);
        confirmForm.append(el("pre", { class: "factory-output-pre", text: lines.join("\n") }));
      }
    }

    const canConfirm = () => Boolean(wizard.trustConfirmed) && !wizard.confirmLoading &&
      (!prep.autonomous || (wizard.confirmName === recipe.name && uiLevel === "build" && workLevel?.level === "turbo"));
    const save = el("button", {
      class: "btn primary", type: "submit", id: "factory-wizard-confirm-btn",
      text: wizard.confirmLoading ? "Running checks and saving…" : "Confirm and save",
      disabled: !canConfirm(),
    });
    if (prep.autonomous) {
      const id = "factory-wizard-confirm-name";
      confirmForm.append(el("div", { class: "field" },
        el("p", { class: "field-hint", id: "factory-wizard-access", text:
          "Once started, tasks can edit without another prompt and use model credits. Each Git run gets its own branch. Outside Git, edits happen in this folder." }),
        el("label", { attrs: { for: id }, text: "Type " + recipe.name + " to confirm Autonomous" }),
        el("input", { id, type: "text", value: wizard.confirmName || "", disabled: wizard.confirmLoading,
          attrs: { autocomplete: "off", autocapitalize: "none", spellcheck: "false", required: "",
            "aria-describedby": "factory-wizard-access" },
          on: { input: event => {
            props.onWizardField("confirmName", event.target.value);
            save.disabled = !canConfirm();
          } } })));
      if (uiLevel !== "build" || workLevel?.level !== "turbo") {
        confirmForm.append(notice("warn", "Autonomous requires Everything in Settings and Turbo on this computer. Go back to review the level."));
      }
    }
    confirmForm.append(
      el(
        "div",
        { class: "actions" },
        el("button", {
          class: "btn",
          type: "button",
          text: "Back",
          disabled: wizard.confirmLoading,
          on: { click: () => props.onWizardBack() },
        }),
        save,
      ),
    );
    p.body.append(confirmForm);
  } else if (stepNum >= 5 && wizard.confirmResult) {
    const saved = wizard.confirmResult;
    const recipe = saved.recipe || {};
    const local = props.data?.factories?.filter(f => !f.machine && f.name === recipe.name) || [];
    const canDraft = recipe.level === "autonomous" && recipe.limits?.runs_per_day >= 2 &&
      local.length === 1 && local[0].batch_supported === true && !local[0].batch_preview &&
      local[0].folder === recipe.folder && local[0].worker === recipe.worker &&
      JSON.stringify(local[0].checks) === JSON.stringify(recipe.checks) &&
      local[0].effective_level === "autonomous" && local[0].checks_proven &&
      !props.runState?.loading && !props.runState?.listPosting && !props.runState?.task && !props.runState?.hasListDraft;
    p.body.append(
      notice(
        "ok",
        "Saved code factory \"" + (recipe.name || wizard.name) + "\" with proven checks. Its pipeline graph is open below.",
        { title: "Code factory ready" },
      ),
    );
    p.body.append(
      el(
        "div",
        { class: "actions" },
        canDraft && el("button", {
          class: "btn primary", id: "factory-wizard-prepare-list", type: "button", text: "Prepare a list",
          on: { click: () => props.onPrepareCreatedList(recipe) },
        }),
        el("button", {
          class: canDraft ? "btn" : "btn primary",
          type: "button",
          text: "Watch factory",
          on: { click: () => props.onWatchFactory?.({
            name: recipe.name || wizard.name, folder: recipe.folder || wizard.folder,
          }) },
        }),
        el("button", {
          class: "btn",
          type: "button",
          text: "Done",
          on: { click: () => props.onCloseWizard() },
        }),
      ),
    );
  }

  return p.el;
}

function buildGraphPanel(props) {
  const { graphName, graphLoading, graphError, graphData, graphZoom, selectedNodeId } = props;
  const zoomPct = Math.round((graphZoom || 1) * 100);

  const p = panel("Pipeline graph: " + graphName, {
    id: "factory-graph-panel",
    actions: [
      el("button", {
        class: "btn sm quiet",
        type: "button",
        id: "factory-graph-close",
        text: "Close",
        on: { click: () => props.onCloseGraph() },
      }),
    ],
  });

  if (graphLoading && !graphData) {
    p.body.append(skeleton(4, "factory pipeline graph"));
    return p.el;
  }

  if (graphError) {
    p.body.append(
      notice("danger", graphError, {
        actions: [
          el("button", {
            class: "btn sm",
            type: "button",
            text: "Try again",
            on: { click: () => props.onOpenGraph(graphName) },
          }),
        ],
      }),
    );
    return p.el;
  }

  if (!graphData) return p.el;

  const toolbar = el(
    "div",
    { class: "factory-graph-toolbar" },
    el(
      "div",
      { class: "factory-graph-meta" },
      chip(levelLabel(graphData.level), levelChipKind(graphData.level)),
      chip(graphData.checks_proven ? "Setup checks proven" : "Setup checks unproven", graphData.checks_proven ? "ok" : "warn"),
      el("span", { text: "Worker: " + (graphData.worker || "auto") }),
      el("code", { class: "factory-folder-code", text: graphData.folder || "" }),
      levelNote(graphData.level_note, "factory-graph-level-note"),
    ),
    el(
      "div",
      { class: "factory-zoom-controls" },
      el("button", {
        class: "btn sm",
        type: "button",
        id: "factory-zoom-out",
        text: "Zoom out",
        attrs: { "aria-label": "Zoom out" },
        on: { click: () => props.onZoomChange(-0.2) },
      }),
      el("span", {
        class: "factory-zoom-readout",
        id: "factory-zoom-level",
        text: zoomPct + "%",
      }),
      el("button", {
        class: "btn sm",
        type: "button",
        id: "factory-zoom-in",
        text: "Zoom in",
        attrs: { "aria-label": "Zoom in" },
        on: { click: () => props.onZoomChange(0.2) },
      }),
      el("button", {
        class: "btn sm quiet",
        type: "button",
        id: "factory-zoom-reset",
        text: "Reset",
        on: { click: () => props.onZoomReset() },
      }),
    ),
  );
  p.body.append(toolbar);

  const nodes = Array.isArray(graphData.nodes) ? graphData.nodes : [];
  const links = Array.isArray(graphData.links) ? graphData.links : [];

  const cols = Math.min(5, Math.max(1, nodes.length));
  const rows = Math.max(1, Math.ceil(nodes.length / cols));
  const nodeW = 148;
  const nodeH = 62;
  const gapX = 48;
  const gapY = 64;
  const padX = 36;
  const padY = 40;
  const baseW = padX * 2 + cols * nodeW + Math.max(0, cols - 1) * gapX;
  const baseH = padY * 2 + rows * nodeH + Math.max(0, rows - 1) * gapY + 26;

  const zoom = Math.max(0.6, Math.min(2.0, graphZoom || 1));
  const vbW = +(baseW / zoom).toFixed(2);
  const vbH = +(baseH / zoom).toFixed(2);
  const vbX = +((baseW - vbW) / 2).toFixed(2);
  const vbY = +((baseH - vbH) / 2).toFixed(2);

  const ns = getSvgNamespace();
  const svg = svgEl(ns, "svg", {
    id: "factory-graph-svg",
    class: "factory-graph-svg",
    viewBox: vbX + " " + vbY + " " + vbW + " " + vbH,
    role: "img",
    "aria-label": "Code factory pipeline for " + graphName,
    "data-zoom": String(zoomPct),
  });

  const defs = svgEl(ns, "defs");
  const marker = svgEl(ns, "marker", {
    id: "factory-arrow",
    viewBox: "0 0 10 10",
    refX: "8",
    refY: "5",
    markerWidth: "6",
    markerHeight: "6",
    orient: "auto-start-reverse",
  });
  marker.append(svgEl(ns, "path", { d: "M 0 1 L 10 5 L 0 9 z", class: "factory-arrow-head" }));
  defs.append(marker);

  const loopMarker = svgEl(ns, "marker", {
    id: "factory-arrow-loop",
    viewBox: "0 0 10 10",
    refX: "8",
    refY: "5",
    markerWidth: "6",
    markerHeight: "6",
    orient: "auto-start-reverse",
  });
  loopMarker.append(svgEl(ns, "path", { d: "M 0 1 L 10 5 L 0 9 z", class: "factory-arrow-head-loop" }));
  defs.append(loopMarker);
  svg.append(defs);

  const posById = new Map();
  const indexById = new Map();
  nodes.forEach((node, idx) => {
    const row = Math.floor(idx / cols);
    const colInRow = idx % cols;
    const x = padX + colInRow * (nodeW + gapX);
    const y = padY + row * (nodeH + gapY);
    posById.set(node.id, { x, y, cx: x + nodeW / 2, cy: y + nodeH / 2, row, col: colInRow });
    indexById.set(node.id, idx);
  });

  const edgesGroup = svgEl(ns, "g", { class: "factory-edges" });
  for (const link of links) {
    const fromPos = posById.get(link.from);
    const toPos = posById.get(link.to);
    if (!fromPos || !toPos) continue;
    const fromIdx = indexById.get(link.from) ?? 0;
    const toIdx = indexById.get(link.to) ?? 0;
    const isLoop = toIdx <= fromIdx;
    let d = "";
    if (isLoop) {
      const startX = fromPos.cx;
      const startY = fromPos.y + nodeH;
      const endX = toPos.cx;
      const endY = toPos.y + nodeH;
      const arcY = Math.max(startY, endY) + 32;
      d = "M " + startX + " " + startY + " C " + startX + " " + arcY + ", " + endX + " " + arcY + ", " + endX + " " + endY;
    } else if (fromPos.row === toPos.row) {
      const startX = fromPos.x + nodeW;
      const startY = fromPos.cy;
      const endX = toPos.x;
      const endY = toPos.cy;
      d = "M " + startX + " " + startY + " L " + endX + " " + endY;
    } else {
      const startX = fromPos.cx;
      const startY = fromPos.y + nodeH;
      const endX = toPos.cx;
      const endY = toPos.y;
      const midY = (startY + endY) / 2;
      d = "M " + startX + " " + startY + " C " + startX + " " + midY + ", " + endX + " " + midY + ", " + endX + " " + endY;
    }
    edgesGroup.append(
      svgEl(ns, "path", {
        class: "factory-edge" + (isLoop ? " factory-edge-loop" : ""),
        d,
        "marker-end": isLoop ? "url(#factory-arrow-loop)" : "url(#factory-arrow)",
        "data-edge-from": link.from,
        "data-edge-to": link.to,
      }),
    );
  }
  svg.append(edgesGroup);

  const nodesGroup = svgEl(ns, "g", { class: "factory-nodes" });
  for (const node of nodes) {
    const pos = posById.get(node.id);
    if (!pos) continue;
    const isSelected = selectedNodeId === node.id;
    const kindCls = node.kind ? " kind-" + String(node.kind).toLowerCase() : "";
    const g = svgEl(ns, "g", {
      class: "factory-node" + kindCls + (isSelected ? " selected" : ""),
      "data-node-id": node.id,
      role: "button",
      tabindex: "0",
      "aria-pressed": String(isSelected),
      "aria-label": node.label + " step",
    });
    g.addEventListener("click", () => props.onSelectNode(node.id));
    g.addEventListener("keydown", (ev) => {
      if (ev.key === "Enter" || ev.key === " ") {
        ev.preventDefault();
        props.onSelectNode(node.id);
      }
    });

    g.append(
      svgEl(ns, "rect", {
        class: "factory-node-box",
        x: pos.x,
        y: pos.y,
        width: nodeW,
        height: nodeH,
        rx: 10,
        ry: 10,
      }),
    );
    g.append(
      svgEl(
        ns,
        "text",
        {
          class: "factory-node-title",
          x: pos.cx,
          y: pos.y + 27,
          "text-anchor": "middle",
        },
        node.label,
      ),
    );
    g.append(
      svgEl(
        ns,
        "text",
        {
          class: "factory-node-sub",
          x: pos.cx,
          y: pos.y + 46,
          "text-anchor": "middle",
        },
        node.removable ? "Optional step" : "Required step",
      ),
    );
    nodesGroup.append(g);
  }
  svg.append(nodesGroup);

  const viewport = el("div", { class: "factory-graph-viewport" }, svg);

  const selectedNode = nodes.find((n) => n.id === selectedNodeId) || null;
  const detailCard = el("div", { class: "factory-node-detail", id: "factory-node-detail" });

  if (!selectedNode) {
    detailCard.append(
      el("h3", { class: "factory-node-detail-title", text: "Inspect a step" }),
      el("p", {
        class: "factory-guidance-desc",
        text: "Click any step in the pipeline to see what it does, why it is there, what can go wrong, and any enforcement notes.",
      }),
    );
  } else {
    detailCard.append(
      el(
        "div",
        { class: "factory-node-detail-head" },
        el("h3", { class: "factory-node-detail-title", text: selectedNode.label }),
        chip(selectedNode.removable ? "Optional" : "Required", selectedNode.removable ? "" : "accent"),
      ),
      el(
        "dl",
        { class: "factory-guidance-list" },
        el(
          "div",
          { class: "factory-guidance-item" },
          el("dt", { class: "factory-guidance-term", text: "What it does" }),
          el("dd", { class: "factory-guidance-desc", text: selectedNode.summary || "" }),
        ),
        el(
          "div",
          { class: "factory-guidance-item" },
          el("dt", { class: "factory-guidance-term", text: "Why it is there" }),
          el("dd", { class: "factory-guidance-desc", text: selectedNode.why || "" }),
        ),
        el(
          "div",
          { class: "factory-guidance-item" },
          el("dt", { class: "factory-guidance-term", text: "What can go wrong" }),
          el("dd", { class: "factory-guidance-desc", text: selectedNode.risk || "" }),
        ),
      ),
    );

    const protectedPaths = Array.isArray(graphData.protected_paths) ? graphData.protected_paths : [];
    if (graphData.protection_enforced === false) {
      const pathNote = protectedPaths.length
        ? " Protected paths: " + protectedPaths.join(", ") + "."
        : "";
      detailCard.append(
        notice(
          "warn",
          "Protected paths are not enforced by the detected worker engine on this computer." + pathNote,
          { title: "Enforcement note" },
        ),
      );
    } else if (protectedPaths.length) {
      detailCard.append(
        notice(
          "ok",
          "Protected paths are enforced by the worker engine: " + protectedPaths.join(", ") + ".",
          { title: "Enforcement note" },
        ),
      );
    }
  }

  p.body.append(el("div", { class: "factory-graph-layout" }, viewport, detailCard));
  return p.el;
}

function buildFactoryActivity(run, onRefresh) {
  const panel = el("section", { class: "factory-activity", attrs: { "aria-label": "Factory activity" } });
  const rows = run.active;
  const summary = run.checking ? "Checking activity…" : !rows ? "Activity unavailable"
    : rows.length ? "Active tasks (" + rows.length + ")" : "No active tasks recorded";
  panel.append(el("div", { class: "factory-activity-head" },
    el("strong", { text: summary, attrs: { role: "status" } }),
    el("button", {
      id: "factory-tasks-refresh", type: "button", class: "btn sm quiet", text: "Refresh",
      disabled: run.checking || (run.loading && !run.revision),
      on: { click: () => onRefresh(run) },
    }),
  ));
  if (rows?.length) {
    const list = el("ul", { class: "factory-active-list" });
    for (const row of rows) {
      const started = formatClockTime(row.started_at);
      const seconds = Math.floor((run.checkedAt - Date.parse(row.started_at)) / 1000);
      const age = seconds < 86400 ? formatDuration(seconds) : "";
      list.append(el("li", {
        attrs: { "data-active-id": row.id, "data-conflict": row.id === run.conflict ? "true" : null },
      },
        el("span", { class: "factory-active-title", text: row.task_summary || "Task summary unavailable" }),
        el("span", { class: "factory-task-meta", text: [
          row.worker ? "Worker profile " + row.worker : "Worker profile unknown",
          started ? "Started " + started : "Start time unknown",
          age && age + " at refresh",
        ].filter(Boolean).join(" · ") }),
        el("code", { text: row.id }),
      ));
    }
    panel.append(list);
  }
  if (run.latest) {
    const { id, status, finished_at: ended } = run.latest;
    const failed = status === "failed";
    panel.append(el("div", { class: "factory-latest-result", attrs: { role: "status" } },
      el("div", { class: "factory-inline-row" },
        el("strong", { text: "Last recorded result" }),
        chip(failed ? "Command failed" : "Command finished", failed ? "danger" : ""),
        el("time", { class: "factory-task-meta", attrs: { datetime: ended }, text: formatClockTime(ended) }),
      ),
      el("span", { class: "factory-task-meta" }, "Factory record ", el("code", { text: id })),
      el("span", { text: failed ? "Check the worker output before retrying." : "Check the output and any required proof." }),
    ));
  }
  if (!run.checking) {
    const note = !run.checkedAt ? "Could not check the local setup. Refresh before starting."
      : !rows ? "Eva did not return task records."
        : "Checked " + formatClockTime(run.checkedAt) + "." +
          (rows.length ? " A worker may have stopped." : "");
    panel.append(el("span", { class: "factory-task-meta", text: note }));
  }
  return panel;
}

function buildFactoryCard(factory, props) {
  const {
    uiLevel,
    graphName,
    runPanelName,
    runState,
    levelPanelName,
    levelState,
    confirmDeleteName,
    deletingName,
    actionError,
  } = props;

  const isGraphOpen = !factory.machine && graphName === factory.name;
  const card = el("article", {
    class: "factory-card" + (isGraphOpen ? " selected" : ""),
    attrs: {
      "data-factory-name": factory.name,
      "data-factory-key": JSON.stringify([factory.machine || "", factory.name, factory.folder]),
    },
  });

  const checksText = factory.checks_proven ? "Setup checks proven" : "Setup checks unproven";
  const isRemote = Boolean(factory.machine);
  const head = el(
    "div",
    { class: "factory-card-head" },
    el(
      "div",
      { class: "factory-card-title-row" },
      el("h2", { class: "factory-card-name", text: factory.name }),
      isRemote ? el("span", { class: "factory-remote", text: factory.machine + " · View only" }) : null,
      factory.source === "discovered" ? chip("discovered") : null,
      chip(levelLabel(factory.level), levelChipKind(factory.level)),
      el("span", { class: "factory-check-state" + (factory.checks_proven ? "" : " unproven"), text: checksText }),
      batchSnapshot(factory),
    ),
    isRemote
      ? null
      : el(
          "div",
          { class: "factory-card-actions" },
          el("button", {
            class: "btn sm quiet",
            type: "button",
            text: "Watch",
            attrs: { "data-action": "watch-factory", "data-factory": factory.name, "aria-label": "Watch " + factory.name },
            on: { click: () => props.onWatchFactory && props.onWatchFactory(factory) },
          }),
          el("button", {
            class: "btn sm quiet",
            type: "button",
            text: isGraphOpen ? "Graph open" : "Graph",
            attrs: { "data-action": "open-graph", "data-factory": factory.name, "aria-label": "Open graph for " + factory.name },
            on: { click: () => props.onOpenGraph(factory.name) },
          }),
          el("button", {
            class: "btn sm",
            type: "button",
            text: runPanelName === factory.name ? "Hide tasks" : "Tasks and runs",
            attrs: {
              "data-action": "run-task", "data-factory": factory.name, "aria-expanded": String(runPanelName === factory.name),
              "aria-label": (runPanelName === factory.name ? "Hide tasks for " : "Tasks and runs for ") + factory.name,
            },
            on: { click: () => props.onToggleRunPanel(factory.name) },
          }),
        ),
  );

  const checksSummary =
    Array.isArray(factory.checks) && factory.checks.length
      ? "Checks: " + factory.checks.join(" && ")
      : "No checks configured";
  const meta = el(
    "div",
    { class: "factory-card-meta" },
    el("code", { class: "factory-folder-code", text: factory.folder || "" }),
    el("span", { text: "Worker: " + (factory.worker || "auto") }),
    el("span", { text: checksSummary }),
    factory.planner_model ? el("span", { text: "Model preference · " + factory.planner_model }) : null,
  );

  // Keep the safety level in view and group setup changes with their context.
  const folder = String(factory.folder || "").split(/[\\/]/).filter(Boolean).pop();
  const settings = el("details", { class: "factory-settings" },
    el("summary", { attrs: { "aria-label": "Setup for " + factory.name } }, "Setup", icon("chevron"),
      folder && folder !== factory.name ? el("span", { text: folder, title: factory.folder }) : null),
    meta,
  );
  if (!isRemote) {
    settings.append(el(
      "div",
      { class: "factory-settings-actions" },
      el("button", {
        class: "btn sm",
        type: "button",
        text: "Change level",
        attrs: { "data-action": "change-level", "data-factory": factory.name },
        on: { click: () => props.onToggleLevelPanel(factory) },
      }),
      confirmDeleteName === factory.name
        ? el(
            "span",
            { class: "factory-inline-row" },
            el("button", {
              class: "btn sm danger",
              type: "button",
              text: deletingName === factory.name ? "Deleting…" : "Confirm delete",
              attrs: {
                "data-action": "confirm-delete-factory",
                "data-factory": factory.name,
                disabled: deletingName === factory.name ? "" : null,
              },
              on: { click: () => props.onDeleteFactory(factory.name) },
            }),
            el("button", {
              class: "btn sm quiet",
              type: "button",
              text: "Cancel",
              on: { click: () => props.onCancelDelete() },
            }),
          )
        : el("button", {
            class: "btn sm quiet",
            type: "button",
            text: "Delete",
            attrs: { "data-action": "delete-factory", "data-factory": factory.name },
            on: { click: () => props.onAskDelete(factory.name) },
          }),
    ));
  }
  card.append(head);
  if (factory.purpose) card.append(el("p", { class: "factory-card-purpose", text: factory.purpose }));
  card.append(settings);
  const cardLevelNote = levelNote(factory.level_note);
  if (cardLevelNote) {
    cardLevelNote.dataset.levelNote = factory.name;
    card.append(cardLevelNote);
  }

  if (!isRemote && actionError) {
    card.append(notice("danger", actionError));
  }

  // Inline Run a task panel
  if (!isRemote && runState && runPanelName === factory.name) {
    const taskInput = el("textarea", {
      id: "factory-run-task-input",
      rows: 3,
      value: runState.task || "",
      disabled: runState.loading,
      attrs: { placeholder: "Describe the coding task to run…", autocomplete: "off" },
      on: { input: (ev) => props.onRunField(runState, "task", ev.target.value) },
    });
    const taskGuard = guardSavedText(taskInput);
    const dryRunCheck = el("input", {
      id: "factory-run-dry-run",
      type: "checkbox",
      disabled: runState.loading,
      attrs: { checked: runState.dryRun ? "" : null },
      on: { change: (ev) => props.onRunField(runState, "dryRun", Boolean(ev.target.checked)) },
    });
    const claimed = runState.conflict && runState.active?.some((row) => row.id === runState.conflict);
    const legacy = runState.checkedAt && !runState.revision;
    const runForm = el(
      "form",
      {
        class: "factory-subpanel",
        on: {
          submit: (ev) => {
            ev.preventDefault();
            if (handleTemplateCommand(taskInput, "Factory")) return;
            if (taskGuard.valid()) props.onSubmitRun(runState);
          },
        },
      },
      el("h3", { class: "factory-subpanel-title", text: "Run a task in " + factory.name }),
      el("div", { class: "factory-run-target" },
        el("code", { text: factory.folder }),
        el("span", { class: "factory-task-meta", text: [
          "Local", "Profile " + factory.worker, levelLabel(factory.effective_level || factory.level),
        ].join(" · ") }),
      ),
      runState.error && !runState.changed ? notice(runState.conflict ? "warn" : "danger", runState.error) : null,
      runState.changed ? notice("warn", runState.error, {
        actions: [el("button", {
          type: "button", class: "btn sm", text: "Review changes", id: "factory-tasks-review",
          disabled: runState.loading || props.loading, on: { click: () => props.onReviewChange(runState) },
        })],
      }) : buildFactoryActivity(runState, props.onRefreshTasks),
      el(
        "div",
        { class: "field" },
        el("label", { attrs: { for: "factory-run-task-input" }, text: "Task" }),
        withTemplates(taskInput, "Factory"),
        taskGuard.warning,
      ),
      el(
        "label",
        { class: "factory-checkbox-label", attrs: { for: "factory-run-dry-run" } },
        dryRunCheck,
        el("span", { text: "Preview command only (dry run)" }),
      ),
      legacy && !runState.changed ? notice("warn",
        "This older host cannot lock the reviewed setup. Eva will recheck it before running. Changes are still possible.",
      ) : null,
      el(
        "div",
        { class: "actions" },
        el("button", {
          class: "btn sm primary",
          type: "submit",
          id: "factory-run-submit",
          text: runState.loading ? (runState.dryRun ? "Previewing…" : "Waiting for result…")
            : runState.dryRun ? "Preview command" : legacy ? "Recheck and run" : "Run task",
          disabled: Boolean(claimed || runState.loading || runState.changed || !runState.checkedAt),
        }),
        el("button", {
          class: "btn sm quiet",
          type: "button",
          text: runState.loading && !runState.dryRun ? "Hide" : "Close",
          on: { click: () => props.onToggleRunPanel(factory.name) },
        }),
      ),
    );
    if (runState.result) {
      const res = runState.result;
      const lines = [];
      if (res.command_line) lines.push("$ " + res.command_line);
      if (res.exit_code !== undefined && res.exit_code !== null) {
        lines.push("Exit code: " + res.exit_code);
      }
      if (res.stdout) lines.push(res.stdout);
      if (res.stderr) lines.push(res.stderr);
      const failed = Number.isInteger(res.exit_code) && res.exit_code !== 0;
      const message = res.dry_run ? "Preview only. No run started."
        : failed ? "Run failed with exit code " + res.exit_code + "."
          : res.exit_code === 0 ? "Command finished with exit code 0."
            : "No exit code returned. Check the result before starting again.";
      runForm.append(
        notice(failed ? "danger" : res.dry_run || res.exit_code === 0 ? "ok" : "warn", message),
        el("pre", { class: "factory-output-pre", text: lines.join("\n") }),
      );
    }
    card.append(withTaskList(runForm, factory, runState, props));
  }

  // Inline Change level panel
  if (!isRemote && levelPanelName === factory.name) {
    const sub = el("div", {
      class: "factory-subpanel",
      attrs: { "data-level-panel": factory.name },
    });
    sub.append(el("h3", { class: "factory-subpanel-title", text: "Change level for " + factory.name }));

    const currentChoice = levelState.choice || factory.level || "guarded";
    const choicesRow = el("div", { class: "actions" });
    const panelLevelIds = uiLevel === "build" ? ["guarded", "assisted", "autonomous"] : ["guarded", "assisted"];

    for (const opt of panelLevelIds) {
      const block = factoryLevelBlock(props.workLevel, opt);
      choicesRow.append(
        el("button", {
          class: "btn sm" + (currentChoice === opt ? " primary" : ""),
          type: "button",
          text: levelLabel(opt),
          disabled: Boolean(block),
          attrs: { "data-level-option": opt, title: block ? block.text : null },
          on: { click: () => props.onSelectLevelOption(opt) },
        }),
      );
    }

    sub.append(choicesRow);
    for (const hint of blockedLevelHints(props.workLevel, panelLevelIds)) sub.append(hint);
    const panelLevelNote = levelNote(factory.level_note);
    if (panelLevelNote) sub.append(panelLevelNote);

    if (uiLevel !== "build") {
      sub.append(
        el("p", {
          class: "field-hint",
          text: "To see Autonomous, choose Everything in Settings → General. It also needs Turbo, proven checks and limits.",
        }),
      );
    }

    if (currentChoice === "autonomous" && uiLevel === "build") {
      const minutesVal = levelState.minutesPerRun || 20;
      const atOnceVal = levelState.runsAtOnce || 1;
      const perDayVal = levelState.runsPerDay || 5;

      sub.append(
        el(
          "div",
          { class: "factory-limits-grid" },
          el(
            "div",
            { class: "field" },
            el("label", { attrs: { for: "factory-limit-minutes" }, text: "Minutes per run" }),
            el("input", {
              id: "factory-limit-minutes",
              type: "number",
              value: String(minutesVal),
              attrs: { min: "1", max: "240" },
              on: { input: (ev) => props.onLevelField("minutesPerRun", Number(ev.target.value) || 0) },
            }),
          ),
          el(
            "div",
            { class: "field" },
            el("label", { attrs: { for: "factory-limit-at-once" }, text: "Runs at once" }),
            el("input", {
              id: "factory-limit-at-once",
              type: "number",
              value: String(atOnceVal),
              attrs: { min: "1", max: "10" },
              on: { input: (ev) => props.onLevelField("runsAtOnce", Number(ev.target.value) || 0) },
            }),
          ),
          el(
            "div",
            { class: "field" },
            el("label", { attrs: { for: "factory-limit-per-day" }, text: "Runs per day" }),
            el("input", {
              id: "factory-limit-per-day",
              type: "number",
              value: String(perDayVal),
              attrs: { min: "1", max: "100" },
              on: { input: (ev) => props.onLevelField("runsPerDay", Number(ev.target.value) || 0) },
            }),
          ),
        ),
      );

      if (!levelState.confirmDialogOpen) {
        sub.append(
          el(
            "div",
            { class: "actions" },
            el("button", {
              class: "btn sm primary",
              type: "button",
              id: "factory-autonomous-review-btn",
              text: "Review Autonomous confirmation",
              on: { click: () => props.onOpenAutonomousConfirm() },
            }),
            el("button", {
              class: "btn sm quiet",
              type: "button",
              text: "Cancel",
              on: { click: () => props.onCloseLevelPanel() },
            }),
          ),
        );
      } else {
        const nameMatches = String(levelState.confirmName || "").trim() === factory.name;
        const confirmBox = el(
          "div",
          {
            class: "factory-confirm-box",
            id: "factory-autonomous-confirm-dialog",
            attrs: { role: "dialog", "aria-label": "Confirm Autonomous level" },
          },
          el("h4", { class: "factory-confirm-title", text: "Confirm Autonomous mode" }),
          el("p", {
            class: "factory-confirm-text",
            text:
              "Folder: " +
              (factory.folder || "") +
              ". Limits: " +
              minutesVal +
              " minutes per run, " +
              atOnceVal +
              " run at once, " +
              perDayVal +
              " runs per day. Tasks can start without another prompt. A worker may still ask for review.",
          }),
          el(
            "div",
            { class: "field" },
            el("label", {
              attrs: { for: "factory-autonomous-confirm-input" },
              text: "Type the factory name (" + factory.name + ") to confirm",
            }),
            el("input", {
              id: "factory-autonomous-confirm-input",
              type: "text",
              value: levelState.confirmName || "",
              attrs: { placeholder: factory.name, autocomplete: "off" },
              on: { input: (ev) => props.onLevelField("confirmName", ev.target.value) },
            }),
          ),
          el(
            "div",
            { class: "actions" },
            el("button", {
              class: "btn sm primary",
              type: "button",
              id: "factory-autonomous-submit-btn",
              text: levelState.saving ? "Saving…" : "Confirm Autonomous",
              attrs: { disabled: nameMatches && !levelState.saving ? null : "" },
              on: { click: () => props.onSubmitLevel(factory) },
            }),
            el("button", {
              class: "btn sm quiet",
              type: "button",
              text: "Cancel",
              on: { click: () => props.onCloseLevelPanel() },
            }),
          ),
        );
        sub.append(confirmBox);
      }
    } else {
      sub.append(
        el(
          "div",
          { class: "actions" },
          el("button", {
            class: "btn sm primary",
            type: "button",
            id: "factory-level-save-btn",
            text: levelState.saving ? "Saving…" : "Save level",
            attrs: { disabled: levelState.saving ? "" : null },
            on: { click: () => props.onSubmitLevel(factory) },
          }),
          el("button", {
            class: "btn sm quiet",
            type: "button",
            text: "Cancel",
            on: { click: () => props.onCloseLevelPanel() },
          }),
        ),
      );
    }

    if (levelState.error) {
      sub.append(errorWithCommand(levelState.error, levelState.errorCommand));
    }

    card.append(sub);
  }

  return card;
}
function buildMakersPanel(props, root) {
  const p = panel("Create local tools", { id: "makers-panel" });

  if (props.makersLoading && !props.makersData) {
    p.body.append(skeleton(2, "makers"));
    return p.el;
  }

  if (props.makersError) {
    p.body.append(
      notice("danger", props.makersError, {
        title: "Could not load makers",
        actions: props.onRetryMakers
          ? [
              el("button", {
                class: "btn sm",
                type: "button",
                text: "Try again",
                on: { click: () => props.onRetryMakers() },
              }),
            ]
          : [],
      }),
    );
  }

  const makersList =
    props.makersData && Array.isArray(props.makersData.makers) ? props.makersData.makers : [];
  const skillMeta = makersList.find((m) => m && m.id === "skill") || null;
  const mcpMeta = makersList.find((m) => m && m.id === "mcp") || null;
  const rules =
    props.makersData && Array.isArray(props.makersData.validation_rules)
      ? props.makersData.validation_rules
      : [];

  const skillForm = props.makerSkillForm || {
    name: "",
    description: "",
    instructions: "",
    submitting: false,
    error: "",
    result: null,
  };
  const mcpForm = props.makerMcpForm || {
    id: "",
    name: "",
    toolName: "",
    toolDescription: "",
    commandApproved: false,
    submitting: false,
    error: "",
    result: null,
  };

  // Both drafts stay mounted. The view remembers only the open section,
  // while form values and explicit sandbox consent belong to the controller.
  const choices = el("div", { class: "makers-grid" });
  const rulesRow = el("ul", { class: "makers-rules-row", id: "makers-rules-row" },
    rules.map(rule => el("li", { text: rule })));
  p.body.append(choices, rulesRow);
  const makers = [];
  function show(id) {
    root.dataset.openMaker = id;
    rulesRow.hidden = !id || !rules.length;
    for (const item of makers) {
      item.trigger.setAttribute("aria-expanded", String(item.id === id));
      item.card.hidden = item.id !== id;
    }
  }
  function addMaker(id, form, meta, title, caption, symbol) {
    const card = el("section", {
      class: "maker-card", id: "maker-" + id + "-card",
      attrs: { "aria-labelledby": "maker-" + id + "-open" },
    });
    const trigger = el("button", {
      type: "button", class: "maker-choice", id: "maker-" + id + "-open",
      attrs: { "aria-controls": card.id },
      on: { click: () => {
        const opening = root.dataset.openMaker !== id;
        show(opening ? id : "");
        if (opening) p.el.scrollIntoView({ block: "nearest", behavior: "instant" });
      } },
    }, icon(symbol), el("span", { class: "maker-choice-label" },
      el("strong", { text: meta?.title || title }),
      el("span", { text: form.submitting ? "Checking…" : form.error ? "Review the error" :
        form.result ? "View last result" : caption })), icon("chevron"));
    choices.append(trigger);
    makers.push({ id, card, trigger });
    const description = id === "skill"
      ? "Validate a reusable skill before turning it on."
      : "Create a local MCP server. It stays disabled after its sandbox test until you review it.";
    card.append(el("div", { class: "maker-card-head" },
      el("p", { class: "maker-card-desc", text: meta?.description || description }),
      meta?.level ? chip(meta.level) : null,
    ));
    p.body.append(card);
    return card;
  }
  const skillCard = addMaker("skill", skillForm, skillMeta, "New skill", "Write reusable instructions", "templates");

  const skillFormEl = el("form", {
    class: "maker-form",
    id: "maker-skill-form",
    on: {
      submit: (e) => {
        e.preventDefault();
        if (props.onSubmitMakerSkill) props.onSubmitMakerSkill();
      },
    },
  });
  skillFormEl.append(
    el(
      "label",
      { class: "field" },
      el("span", { class: "field-label", text: "Skill name" }),
      el("input", {
        class: "input",
        id: "maker-skill-name",
        type: "text",
        placeholder: "release-notes",
        value: skillForm.name || "",
        on: { input: (e) => props.onMakerSkillField && props.onMakerSkillField("name", e.target.value) },
      }),
    ),
    el(
      "label",
      { class: "field" },
      el("span", { class: "field-label", text: "When to use it" }),
      el("input", {
        class: "input",
        id: "maker-skill-description",
        type: "text",
        placeholder: "Summarize recent changes in plain language",
        value: skillForm.description || "",
        on: {
          input: (e) => props.onMakerSkillField && props.onMakerSkillField("description", e.target.value),
        },
      }),
    ),
    el(
      "label",
      { class: "field" },
      el("span", { class: "field-label", text: "Instructions" }),
      el("textarea", {
        class: "input maker-textarea",
        id: "maker-skill-instructions",
        rows: 4,
        placeholder: "List user-visible improvements first, then fixes.",
        value: skillForm.instructions || "",
        on: {
          input: (e) => props.onMakerSkillField && props.onMakerSkillField("instructions", e.target.value),
        },
      }),
    ),
    el(
      "div",
      { class: "maker-form-actions" },
      el("button", {
        class: "btn primary",
        id: "maker-skill-submit",
        type: "submit",
        disabled: Boolean(skillForm.submitting),
        text: skillForm.submitting ? "Building & validating…" : "Build & validate skill",
      }),
    ),
  );
  skillCard.append(skillFormEl);

  if (skillForm.error) {
    const errNotice = notice("danger", skillForm.error);
    errNotice.id = "maker-skill-error";
    skillCard.append(errNotice);
  }

  if (skillForm.result) {
    const res = skillForm.result;
    const validation = res.validation || {};
    const isValid = validation.valid !== false;
    const errors = Array.isArray(validation.errors) ? validation.errors : [];
    const warnings = Array.isArray(validation.warnings) ? validation.warnings : [];
    const resultBox = el(
      "div",
      { class: "maker-result", id: "maker-skill-result", attrs: { "data-valid": isValid ? "true" : "false" } },
      el(
        "div",
        { class: "maker-result-head" },
        el("strong", { text: res.name || "Skill staged" }),
        chip(isValid ? "Valid" : "Needs fixes", isValid ? "ok" : "danger"),
        chip("Disabled", "warn"),
      ),
      el("p", {
        class: "maker-result-notice",
        text: res.notice || "Not enabled yet — review before turning on",
      }),
      res.dir
        ? el(
            "p",
            { class: "maker-result-path" },
            "Staged path: ",
            el("code", { class: "factory-folder-code", text: res.dir }),
          )
        : null,
      errors.length
        ? el(
            "ul",
            { class: "maker-result-list is-error" },
            errors.map((msg) => el("li", { text: String(msg) })),
          )
        : el("p", { class: "maker-result-meta", text: "All validation checks passed." }),
      warnings.length
        ? el(
            "ul",
            { class: "maker-result-list is-warn" },
            warnings.map((msg) => el("li", { text: String(msg) })),
          )
        : null,
    );
    skillCard.append(resultBox);
  }

  const mcpCard = addMaker("mcp", mcpForm, mcpMeta, "New tool server", "Make a tool for your agents and test it", "plugins");

  const approveCheckbox = el("input", {
    type: "checkbox",
    id: "maker-mcp-approve",
    checked: Boolean(mcpForm.commandApproved),
    on: {
      change: (e) => props.onMakerMcpField && props.onMakerMcpField("commandApproved", Boolean(e.target.checked)),
    },
  });

  const mcpFormEl = el("form", {
    class: "maker-form",
    id: "maker-mcp-form",
    on: {
      submit: (e) => {
        e.preventDefault();
        if (props.onSubmitMakerMcp) props.onSubmitMakerMcp();
      },
    },
  });
  mcpFormEl.append(
    el(
      "div",
      { class: "maker-form-row" },
      el(
        "label",
        { class: "field" },
        el("span", { class: "field-label", text: "Server ID" }),
        el("input", {
          class: "input",
          id: "maker-mcp-id",
          type: "text",
          placeholder: "notes-helper",
          value: mcpForm.id || "",
          on: { input: (e) => props.onMakerMcpField && props.onMakerMcpField("id", e.target.value) },
        }),
      ),
      el(
        "label",
        { class: "field" },
        el("span", { class: "field-label", text: "Display name" }),
        el("input", {
          class: "input",
          id: "maker-mcp-name",
          type: "text",
          placeholder: "Notes Helper",
          value: mcpForm.name || "",
          on: { input: (e) => props.onMakerMcpField && props.onMakerMcpField("name", e.target.value) },
        }),
      ),
    ),
    el(
      "div",
      { class: "maker-form-row" },
      el(
        "label",
        { class: "field" },
        el("span", { class: "field-label", text: "Tool name" }),
        el("input", {
          class: "input",
          id: "maker-mcp-tool-name",
          type: "text",
          placeholder: "list_notes",
          value: mcpForm.toolName || "",
          on: { input: (e) => props.onMakerMcpField && props.onMakerMcpField("toolName", e.target.value) },
        }),
      ),
      el(
        "label",
        { class: "field" },
        el("span", { class: "field-label", text: "What the tool does" }),
        el("input", {
          class: "input",
          id: "maker-mcp-tool-description",
          type: "text",
          placeholder: "List recent notes from this workspace",
          value: mcpForm.toolDescription || "",
          on: {
            input: (e) => props.onMakerMcpField && props.onMakerMcpField("toolDescription", e.target.value),
          },
        }),
      ),
    ),
    el(
      "label",
      { class: "factory-checkbox-label maker-approve-label" },
      approveCheckbox,
      el("span", { text: "I approve running the generated server in a scrubbed sandbox to test its tools" }),
    ),
    el(
      "div",
      { class: "maker-form-actions" },
      el("button", {
        class: "btn primary",
        id: "maker-mcp-submit",
        type: "submit",
        disabled: Boolean(mcpForm.submitting),
        text: mcpForm.submitting ? "Building & testing…" : "Build & test MCP server",
      }),
    ),
  );
  mcpCard.append(mcpFormEl);

  if (mcpForm.error) {
    const errNotice = notice("danger", mcpForm.error);
    errNotice.id = "maker-mcp-error";
    mcpCard.append(errNotice);
  }

  if (mcpForm.result) {
    const res = mcpForm.result;
    const server = res.server || {};
    const enabled = Boolean(server.enabled ?? res.enabled);
    const validation = res.validation || {};
    const tools = Array.isArray(validation.tools) ? validation.tools : [];
    const resultBox = el(
      "div",
      {
        class: "maker-result",
        id: "maker-mcp-result",
        attrs: { "data-enabled": enabled ? "true" : "false" },
      },
      el(
        "div",
        { class: "maker-result-head" },
        el("strong", { text: (server.name || server.id || "MCP server") + (server.id ? " (" + server.id + ")" : "") }),
        chip(enabled ? "Enabled" : "Disabled (enabled: false)", enabled ? "ok" : "warn"),
        validation.ok ? chip("Sandbox tested", "ok") : null,
      ),
      el("p", {
        class: "maker-result-notice",
        text: res.notice || "Not enabled yet — review before turning on",
      }),
      tools.length
        ? el(
            "div",
            { class: "maker-tools-block", id: "maker-mcp-tools" },
            el("p", { class: "maker-result-meta", text: "Discovered tools (" + tools.length + "):" }),
            el(
              "ul",
              { class: "maker-result-list" },
              tools.map((tool) =>
                el(
                  "li",
                  {},
                  el("code", { class: "factory-folder-code", text: tool.name || "tool" }),
                  tool.description ? " — " + tool.description : "",
                ),
              ),
            ),
          )
        : el("p", { class: "maker-result-meta", text: "No tools were reported by the sandbox check." }),
    );
    mcpCard.append(resultBox);
  }

  show(root.dataset.openMaker);
  return p.el;
}


function buildMachineSwitcher(machines, selected, onChange) {
  const choices = [
    { id: "local", label: "This computer" },
    ...machines.map(m => ({ id: m, label: m })),
    { id: "all", label: "All machines" },
  ];
  const current = choices.find(item => item.id === selected);
  const summary = el("summary", { title: "Choose a computer" },
    icon(selected === "local" ? "computer" : "machines"),
    el("span", { text: current?.label || selected }), icon("chevron"));
  const menu = el("details", { class: "machine-switcher" }, summary);
  menu.append(el("div", {
    class: "factory-machines", attrs: { role: "group", "aria-label": "Choose a computer" },
  }, choices.map(item => el("button", {
    class: "btn quiet", type: "button", text: item.label,
    attrs: { "aria-pressed": String(selected === item.id) },
    on: { click: () => {
      menu.open = false;
      summary.focus();
      if (item.id !== selected) onChange?.(item.id);
    } },
  }))));
  menu.addEventListener("keydown", event => {
    if (event.key === "Escape" && menu.open) {
      event.preventDefault();
      menu.open = false;
      summary.focus();
    }
  });
  return menu;
}

function proofStatusInfo(raw) {
  const status = normalizeProofStatus(raw);
  if (status === "verified") return { status, label: "Verified", chipKind: "ok" };
  if (status === "failed") return { status, label: "Failed", chipKind: "danger" };
  return { status: "unproven", label: "Unproven", chipKind: "warn" };
}

function commandOutcomeInfo(raw) {
  const clean = String(raw || "").trim().toLowerCase();
  if (clean === "pass") return { label: "Pass", chipKind: "ok" };
  if (clean === "fail") return { label: "Fail", chipKind: "danger" };
  if (clean === "blocked") return { label: "Blocked", chipKind: "warn" };
  return { label: "Not run", chipKind: "" };
}

function artifactStatusInfo(raw) {
  const clean = String(raw || "").trim().toLowerCase();
  if (clean === "captured") return { label: "Captured", chipKind: "ok" };
  if (clean === "error") return { label: "Error", chipKind: "danger" };
  return { label: "Unavailable", chipKind: "warn" };
}

function fileBasename(rawPath) {
  const text = String(rawPath || "").trim();
  if (!text) return "";
  const parts = text.split(/[\\/]/).filter(Boolean);
  return parts.length ? parts[parts.length - 1] : text;
}

function buildProofCard(entry) {
  const nested = entry && entry.proof && typeof entry.proof === "object" ? entry.proof : {};
  const info = proofStatusInfo(entry.status || nested.status);
  const runId = String(entry.run_id || nested.run_id || entry.id || "run").trim();
  const factoryName = String(entry.factory || nested.factory || "").trim();
  const fullSha = String(entry.candidate_sha || nested.candidate_sha || "").trim();
  const shortSha = fullSha ? fullSha.slice(0, 8) : "";
  const createdAt = entry.created_at || nested.created_at || "";
  const summary = String(entry.summary || nested.summary || "").trim();
  const reasons = Array.isArray(entry.reasons) && entry.reasons.length
    ? entry.reasons
    : Array.isArray(nested.reasons)
      ? nested.reasons
      : [];
  const commandChecks = Array.isArray(entry.command_checks) && entry.command_checks.length
    ? entry.command_checks
    : Array.isArray(nested.command_checks)
      ? nested.command_checks
      : [];
  const runtimeArtifacts = Array.isArray(entry.runtime_artifacts) && entry.runtime_artifacts.length
    ? entry.runtime_artifacts
    : Array.isArray(nested.runtime_artifacts)
      ? nested.runtime_artifacts
      : [];
  const artifactPaths = Array.isArray(entry.artifact_paths) ? entry.artifact_paths.filter(Boolean) : [];
  const freshVerifier =
    (entry.fresh_verifier && typeof entry.fresh_verifier === "object" && entry.fresh_verifier) ||
    (nested.fresh_verifier && typeof nested.fresh_verifier === "object" && nested.fresh_verifier) ||
    null;

  const badge = chip(info.label, info.chipKind);
  badge.dataset.proofStatusBadge = info.status;

  const head = el(
    "span",
    { class: "proof-card-head" },
    el(
      "span",
      { class: "proof-card-title-row" },
      badge,
      factoryName ? el("span", { class: "proof-card-factory", text: factoryName }) : null,
      factoryName ? null : el("span", { class: "proof-card-run", text: runId }),
    ),
    el(
      "span",
      { class: "proof-card-meta" },
      shortSha ? el("code", { class: "proof-sha", text: shortSha, attrs: { title: fullSha } }) : null,
      createdAt ? el("span", { class: "proof-time", text: formatDateTime(createdAt) || String(createdAt) }) : null,
    ),
  );

  const card = el(
    "details",
    {
      class: "proof-card is-" + info.status,
      attrs: { "data-proof-id": entry.id, "data-proof-status": info.status, "data-run-id": runId },
    },
    el("summary", { class: "proof-toggle" },
      head,
      summary ? el("span", { class: "proof-summary", text: summary }) : null,
    ),
    factoryName ? el("span", { class: "proof-card-run", text: runId }) : null,
  );

  if (reasons.length) {
    card.append(
      el(
        "ul",
        { class: "proof-reasons" },
        reasons.map((r) => el("li", { text: String(r) })),
      ),
    );
  }

  if (commandChecks.length) {
    const checkList = el("ul", { class: "proof-checks-list" });
    for (const chk of commandChecks) {
      if (!chk || typeof chk !== "object") continue;
      const out = commandOutcomeInfo(chk.outcome);
      const exitText = typeof chk.exit_code === "number" ? "exit " + chk.exit_code : "";
      const excerpt = String(chk.output_excerpt || "").trim();
      checkList.append(
        el(
          "li",
          { class: "proof-check-item" },
          el(
            "div",
            { class: "proof-check-head" },
            chip(out.label, out.chipKind),
            el("code", { class: "proof-cmd", text: String(chk.command || "") }),
            exitText ? el("span", { class: "proof-exit", text: exitText }) : null,
          ),
          excerpt ? el("pre", { class: "proof-excerpt", text: excerpt }) : null,
        ),
      );
    }
    card.append(
      el(
        "div",
        { class: "proof-section" },
        el("h3", { class: "proof-section-title", text: "Command checks" }),
        checkList,
      ),
    );
  }

  if (runtimeArtifacts.length || artifactPaths.length) {
    const artList = el("ul", { class: "proof-artifacts-list" });
    for (const art of runtimeArtifacts) {
      if (!art || typeof art !== "object") continue;
      const artStatus = artifactStatusInfo(art.status);
      const shot = String(art.screenshot_path || "").trim();
      const detail = String(art.detail || "").trim();
      artList.append(
        el(
          "li",
          { class: "proof-artifact-item" },
          chip(artStatus.label, artStatus.chipKind),
          art.url ? el("code", { class: "proof-artifact-url", text: String(art.url) }) : null,
          shot ? el("code", { class: "proof-artifact-file", text: fileBasename(shot), attrs: { title: shot } }) : null,
          detail ? el("span", { class: "proof-artifact-detail", text: detail }) : null,
        ),
      );
    }
    if (!runtimeArtifacts.length) {
      for (const pathItem of artifactPaths) {
        artList.append(
          el(
            "li",
            { class: "proof-artifact-item" },
            el("code", { class: "proof-artifact-file", text: fileBasename(pathItem), attrs: { title: String(pathItem) } }),
          ),
        );
      }
    }
    card.append(
      el(
        "div",
        { class: "proof-section" },
        el("h3", { class: "proof-section-title", text: "Runtime artifacts" }),
        artList,
      ),
    );
  }

  if (freshVerifier) {
    const vInfo = proofStatusInfo(freshVerifier.status);
    const vSummary = String(freshVerifier.summary || "").trim();
    card.append(
      el(
        "div",
        { class: "proof-section proof-verifier" },
        el("h3", { class: "proof-section-title", text: "Fresh-context verifier" }),
        el(
          "div",
          { class: "proof-verifier-row" },
          chip(vInfo.label, vInfo.chipKind),
          vSummary ? el("span", { class: "proof-verifier-summary", text: vSummary }) : null,
        ),
      ),
    );
  }

  return card;
}

function buildProofLedgerPanel(props, previous) {
  const proofs = props.proofsData && Array.isArray(props.proofsData.proofs) ? props.proofsData.proofs : [];
  const p = panel("Proof ledger", {
    id: "factory-proof-ledger",
    count: props.proofsUnavailable ? undefined : proofs.length,
  });

  if (props.proofsLoading && !props.proofsData && !props.proofsUnavailable) {
    p.body.append(skeleton(2, "proof records"));
    return p.el;
  }

  if (props.proofsUnavailable) {
    p.body.append(
      el("p", {
        class: "muted proof-ledger-note",
        id: "proof-ledger-unavailable",
        text: "Proof records are not available on this Eva server yet.",
      }),
    );
    return p.el;
  }

  if (props.proofsError) {
    p.body.append(
      notice("warn", props.proofsError, {
        actions: props.onRetryProofs
          ? [el("button", { class: "btn sm", type: "button", text: "Try again", on: { click: () => props.onRetryProofs() } })]
          : [],
      }),
    );
    return p.el;
  }

  if (!proofs.length) {
    p.body.append(
      el("p", {
        class: "muted proof-ledger-note",
        id: "proof-ledger-empty",
        text: "Enable proof checking on a task to see its results here.",
      }),
    );
    return p.el;
  }

  const list = el("div", { class: "proof-ledger-list", id: "proof-ledger-list" });
  const counts = new Map();
  for (const item of proofs) {
    const card = buildProofCard(item);
    const status = card.dataset.proofStatus;
    counts.set(status, (counts.get(status) || 0) + 1);
    card.open = previous.expanded.has(card.dataset.proofId || card.dataset.runId);
    list.append(card);
  }
  const filters = el("div", {
    class: "proof-filters",
    attrs: { role: "group", "aria-label": "Filter proof records" },
  });
  const select = (status) => {
    for (const btn of filters.children) {
      btn.setAttribute("aria-pressed", String(status === btn.dataset.proofFilter));
    }
    for (const card of list.children) {
      card.hidden = status !== "all" && status !== card.dataset.proofStatus;
    }
  };
  if (counts.size > 1) {
    for (const status of ["all", "failed", "unproven", "verified"]) {
      if (status !== "all" && !counts.has(status)) continue;
      const label = status === "all" ? "All" : proofStatusInfo(status).label;
      filters.append(el("button", {
        type: "button",
        class: "focus-filter",
        attrs: { "data-proof-filter": status },
        on: { click: () => select(status) },
      }, label, counts.has(status) ? el("span", { class: "filter-count", text: counts.get(status) }) : null));
    }
    select(counts.has(previous.status) ? previous.status : "all");
    p.body.append(filters);
  }
  p.body.append(list);
  return p.el;
}

function buildImportDrawer(props) {
  const drawer = props.importDrawer || {};
  const pickImportFolder = (path) => {
    if (props.onPickImportFolder) props.onPickImportFolder(path);
    else if (props.onImportField) props.onImportField("folder", path);
  };
  const p = panel("Import a folder", {
    id: "factory-import-drawer",
  });
  const form = el("form", {
    class: "factory-wizard-form",
    on: {
      submit: (ev) => {
        ev.preventDefault();
        if (props.onSubmitImport) props.onSubmitImport();
      },
    },
  });
  form.append(el("p", { class: "field-hint",
    text: "Choose an existing factory or Git repository on this computer. Eva saves a Guarded setup without running its checks.",
  }));
  const projects = buildProjectQuickPickChips(props.projects, "factory-import", pickImportFolder);
  if (projects) form.append(projects);
  form.append(
    el(
      "div",
      { class: "field" },
      el("label", { attrs: { for: "factory-import-folder" }, text: "Folder on this computer" }),
      el(
        "div",
        { class: "factory-inline-row" },
        el("input", {
          id: "factory-import-folder",
          type: "text",
          value: drawer.folder || "",
          attrs: { placeholder: "/home/user/demo-repo", autocomplete: "off" },
          on: { input: (ev) => props.onImportField && props.onImportField("folder", ev.target.value) },
        }),
        el("button", {
          class: "btn",
          type: "button",
          id: "factory-import-browse",
          text: "Browse folders",
          on: {
            click: () =>
              openFolderPickerDialog({
                purpose: "import", title: "Choose a folder to import",
                startPath: drawer.folder || "",
                confirmLabel: "Use this folder",
                projects: props.projects || [],
                onPick: pickImportFolder,
              }),
          },
        }),
      ),
    ),
    el(
      "div",
      { class: "field" },
      el("label", { attrs: { for: "factory-import-name" }, text: "Factory name (optional)" }),
      el("input", {
        id: "factory-import-name",
        type: "text",
        value: drawer.name || "",
        attrs: { placeholder: "Use the existing name or folder name", autocomplete: "off" },
        on: { input: (ev) => props.onImportField && props.onImportField("name", ev.target.value) },
      }),
    ),
  );
  if (drawer.error) form.append(notice("danger", drawer.error));
  form.append(
    el(
      "div",
      { class: "actions" },
      el("button", {
        class: "btn primary",
        type: "submit",
        id: "factory-import-submit",
        text: drawer.busy ? "Importing…" : "Import folder",
        attrs: { disabled: drawer.busy ? "" : null },
      }),
    ),
  );
  p.body.append(form);
  return p.el;
}

export function renderFactories(host, props) {
  // Preserve open records and filters on data refresh, without persistent
  // storage or carrying choices between workspaces.
  const previous = {
    expanded: new Set(Array.from(host.querySelectorAll(".proof-card[open]"), (card) => card.dataset.proofId || card.dataset.runId)),
    status: host.querySelector('[data-proof-filter][aria-pressed="true"]')?.dataset.proofFilter,
    setup: new Set(Array.from(host.querySelectorAll(".factory-settings[open]"), (item) => item.parentElement.dataset.factoryKey)),
    maker: host.querySelector(".factories-view")?.dataset.openMaker || "",
    step: host.querySelector("#factory-wizard")?.dataset.step,
    machines: Boolean(host.querySelector(".machine-switcher[open]")),
  };
  clear(host);

  const root = el("div", { class: "view factories-view", attrs: { "data-loaded": props.loading ? "false" : "true" } });
  root.dataset.openMaker = previous.maker;
  const machine = props.machine || "local";
  const local = machine === "local" || machine === "all";
  const machines = Array.isArray(props.data?.machines) ? props.data.machines : [];
  const importOpen = local && Boolean(props.importDrawer?.open);
  const setupOpen = local && props.wizard.open && !importOpen;
  if (previous.step !== "3" || !setupOpen || props.wizard.step !== 3) workerPresets.delete(props.wizard);
  const editing = importOpen || (setupOpen && props.wizard.step < 5);
  const rows = Array.isArray(props.data?.factories) ? props.data.factories : [];
  // Some hosts return every computer when the local filter is implicit.
  const factories = rows.filter(f => machine === "all" ||
    (machine === "local" ? !f.machine : f.machine === machine));
  const proofsCount = Array.isArray(props.proofsData?.proofs) ? props.proofsData.proofs.length : undefined;
  const activeTab = props.activeTab || "factories";
  if (activeTab !== "watch") stopWatch();

  const empty = !factories.length && !props.error && !props.loading && !editing;
  const importButton = el("button", {
    class: "btn", type: "button", id: "factory-import-open",
    text: importOpen ? (props.wizard.open ? "Back to setup" : "Close import") : "Import folder",
    on: { click: () => props.onToggleImport?.() },
  });
  const createButton = el("button", {
    class: "btn primary", type: "button", id: empty ? "factory-empty-create" : "factory-create-open",
    on: { click: () => {
      if ((empty && !props.wizard.folder) || props.wizard.step >= 5) props.onOpenWizard();
      else props.onToggleWizard();
    } },
  }, icon("plus"), props.wizard.folder && props.wizard.step < 5 ? "Resume setup" : "New factory");
  const showActions = activeTab === "factories" && local && !empty && (editing || !props.loading || factories.length);
  const head = el("div", { class: "factories-head" },
    el("h1", { class: "title", text: "Build" }),
    showActions ? el("div", { class: "factories-head-actions" }, importButton, !editing && createButton) : null,
  );
  const toolbar = el("div", { class: "factories-toolbar" },
    tabBar({
      id: "factories-tabs",
      ariaLabel: "Build sections",
      active: activeTab,
      items: [
        { id: "factories", label: "Factories", count: factories.length || undefined },
        { id: "watch", label: "Watch" },
        { id: "proofs", label: "Proof Ledger", count: proofsCount },
      ],
      onSelect: (id) => props.onSelectTab && props.onSelectTab(id),
    }),
  );
  if (activeTab === "factories" && !editing && (machines.length || !local)) {
    const switcher = buildMachineSwitcher(machines, machine, props.onMachineChange);
    switcher.open = previous.machines;
    toolbar.append(switcher);
  }
  root.append(head, toolbar);

  if (activeTab === "watch") {
    const watchHost = el("div", { id: "factories-watch-host", class: "factories-watch-host" });
    root.append(watchHost);
    host.append(root);
    // A paired machine can have a factory with exactly the same name and
    // path. Watch reads local sessions only. Match the row the owner chose.
    const canWatch = local && (!props.data?.machine || ["local", "all"].includes(props.data.machine));
    const matches = factories.filter(f => !f.machine && f.name === props.watchFactoryName);
    if (!canWatch || (props.watchFactoryName && (props.error || matches.length !== 1 ||
        !props.watchFactoryFolder || matches[0].folder !== props.watchFactoryFolder))) {
      stopWatch();
      watchHost.append(notice("warn", !canWatch
        ? "Watch shows local projects. Choose this computer in Factories."
        : "This factory changed or is unavailable. Select it again in Factories."));
      return;
    }
    mountEmbeddedWatch(watchHost, {
      factoryName: props.watchFactoryName || "",
      factoryFolder: props.watchFactoryFolder || "",
      onTerminal: props.onWatchTerminal,
    });
    return;
  }

  if (activeTab === "proofs") {
    root.append(buildProofLedgerPanel(props, previous));
    host.append(root);
    return;
  }

  const warnings = props.data && Array.isArray(props.data.warnings) ? props.data.warnings : [];
  if (warnings.length > 0) {
    const msg = warnings.map((w) => (w.machine ? w.machine + ": " : "") + (w.error || "unreachable")).join(" · ");
    root.append(notice("warn", msg, { title: "Remote machine offline" }));
  }

  if (importOpen) {
    root.append(buildImportDrawer(props));
  }

  if (setupOpen) {
    const wizard = buildWizard(props);
    root.append(wizard);
    if (previous.step && previous.step !== wizard.dataset.step) {
      // The app restores scroll on refresh. A new step, especially the
      // folder and command review, must start at the top of its own panel.
      queueMicrotask(() => {
        if (!wizard.isConnected || document.activeElement !== document.body) return;
        const title = wizard.querySelector(".factory-wizard-steps, .panel-body .notice");
        if (title) {
          title.tabIndex = -1;
          title.focus({ preventScroll: true });
        }
        wizard.scrollIntoView({ block: "start", behavior: "instant" });
      });
    }
  } else if (previous.step && !importOpen && local && !props.runState?.prepareList) {
    queueMicrotask(() => {
      if (createButton.isConnected && document.activeElement === document.body) createButton.focus();
    });
  }

  if (props.graphName && local) {
    root.append(buildGraphPanel(props));
  }

  if (props.loading && !props.data?.factories?.length) {
    root.append(skeleton(3, "code factories"));
    host.append(root);
    return;
  }

  if (props.error) {
    root.append(
      notice("danger", props.error, {
        title: "Could not load code factories",
        actions: [
          el("button", {
            class: "btn sm",
            type: "button",
            text: "Try again",
            on: { click: () => props.onRetry() },
          }),
        ],
      }),
    );
  }

  if (!local) {
    root.append(el("p", { class: "factory-list-hint" },
      "Paired factories are view only. ",
      el("button", { class: "btn link", type: "button", text: "Switch to this computer",
        on: { click: () => props.onMachineChange?.("local") } }),
      " to create, import or run a factory."));
  }
  if (empty) {
    root.append(
      el(
        "section",
        { class: "factories-empty-card", id: "factories-empty-state" },
        el("h2", { class: "factories-empty-title", text: local ? "Start with a project folder" : "No factories on " + machine }),
        el("p", {
          class: "factories-empty-text",
          text: local
            ? "A code factory runs tasks in one folder using your checks and approval rules. Create one here or import an existing factory or Git repository."
            : "Select another computer to browse its factories.",
        }),
        local ? el("div", { class: "actions" }, createButton, importButton) : null,
      ),
    );
  } else if (factories.length) {
    const list = el("div", { class: "factories-list", id: "factories-list" });
    if (local && !editing && !props.graphName) {
      list.append(el("p", { class: "factory-list-hint",
        text: "Each factory runs tasks in one folder using its own checks and approval rules.",
      }));
    }
    for (const factory of factories) {
      const card = buildFactoryCard(factory, {
        ...props,
        actionError: (props.actionErrorsByName && props.actionErrorsByName[factory.name]) || "",
      });
      card.querySelector(".factory-settings").open =
        previous.setup.has(card.dataset.factoryKey) || (!factory.machine &&
          (props.confirmDeleteName === factory.name || props.levelPanelName === factory.name));
      list.append(card);
    }
    root.append(list);
  }

  if (local && !editing && !props.makersUnavailable) {
    root.append(buildMakersPanel(props, root));
  }

  host.append(root);
}
