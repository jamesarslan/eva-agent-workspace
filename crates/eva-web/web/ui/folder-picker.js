// Shared, keyboard-navigable server folder picker powered by GET /api/local/folders.
// The Add project dialog (view-projects.js) embeds the browser; the factory forms
// (view-factories.js) open it in its own dialog with openFolderPickerDialog.

import { fetchFolders } from "./api.js";
import { announce, clear, el } from "./dom.js";
import { chip, icon } from "./components.js";

const PICKER_ID = "folder-picker-dialog";

function errorText(err, fallback) {
  if (err?.code === "outside_home") return "This folder points outside the home folder on Eva’s computer.";
  return err && err.message ? err.message : fallback;
}

/** Breadcrumbs from the home folder down to `path`. */
export function crumbsFor(path, homePath) {
  if (!homePath || !path.startsWith(homePath)) return [{ label: "Home", path: homePath || path }];
  const rest = path.slice(homePath.length).split(/[\\/]+/).filter(Boolean);
  const crumbs = [{ label: "Home", path: homePath }];
  let acc = homePath;
  const sep = homePath.includes("\\") && !homePath.includes("/") ? "\\" : "/";
  for (const part of rest) {
    acc = acc.endsWith(sep) ? acc + part : acc + sep + part;
    crumbs.push({ label: part, path: acc });
  }
  return crumbs;
}

function focusFirst(container, selector) {
  const node = container && container.querySelector(selector);
  if (node && typeof node.focus === "function") node.focus();
}

/**
 * A folder browser: breadcrumbs plus a list of folders that ↑/↓, Home/End move through, Enter
 * opens, and ←/Backspace leave. Ids are `<idPrefix>-crumb-<n>` and `<idPrefix>-folder-<n>`.
 *
 * `onChange()` runs whenever the browser needs to be drawn again; `getContainer()` returns the
 * element the browser is drawn in (used to move focus after a folder opens).
 */
export function createFolderBrowser({ idPrefix = "proj", onChange, onUnauthorized, getContainer } = {}) {
  const state = { listing: null, homePath: "", loading: false, error: "" };
  const changed = () => {
    if (onChange) onChange();
  };

  async function load(path = "", { focusList = false, quiet = false } = {}) {
    state.loading = true;
    state.error = "";
    changed();
    try {
      const listing = await fetchFolders(path);
      state.listing = listing;
      if (listing && listing.parent === null) state.homePath = listing.path;
    } catch (err) {
      if (err && err.unauthorized) {
        state.loading = false;
        if (onUnauthorized) onUnauthorized();
        return;
      }
      state.listing = null;
      if (path && err?.status !== 403) {
        // The folder may be gone or outside the home folder: go back to the home folder.
        if (!quiet) state.error = errorText(err, "Could not open that folder.");
        try {
          const home = await fetchFolders("");
          state.listing = home;
          state.homePath = home.path;
        } catch (fallback) {
          if (fallback?.unauthorized && onUnauthorized) onUnauthorized();
          state.error = errorText(fallback, "Could not list your folders.");
        }
      } else {
        state.error = errorText(err, "Could not list your folders.");
      }
    } finally {
      state.loading = false;
      changed();
      if (focusList) {
        const container = getContainer ? getContainer() : null;
        const first = container?.querySelector(".proj-folder-item:not([disabled])");
        if (first) first.focus();
        else focusFirst(container, ".proj-crumb[aria-current], #proj-refresh");
      }
    }
  }

  function listKeys(ev) {
    const items = Array.from(ev.currentTarget.querySelectorAll(".proj-folder-item"));
    const idx = items.indexOf(document.activeElement);
    let next = -1;
    if (ev.key === "ArrowDown") next = Math.min(items.length - 1, idx + 1);
    else if (ev.key === "ArrowUp") next = Math.max(0, idx - 1);
    else if (ev.key === "Home") next = 0;
    else if (ev.key === "End") next = items.length - 1;
    else if ((ev.key === "Enter" || ev.key === "ArrowRight") && idx >= 0 && items[idx]) {
      ev.preventDefault();
      items[idx].click();
      return;
    } else if ((ev.key === "ArrowLeft" || ev.key === "Backspace") && state.listing && state.listing.parent) {
      ev.preventDefault();
      load(state.listing.parent, { focusList: true });
      return;
    }
    if (next >= 0 && items[next]) {
      ev.preventDefault();
      items[next].focus();
    }
  }

  /** The current folder's name for buttons: the last breadcrumb. */
  function currentLabel() {
    const listing = state.listing;
    if (!listing) return "";
    const crumbs = crumbsFor(listing.path, state.homePath);
    return (crumbs[crumbs.length - 1] || {}).label || "";
  }

  /** Nodes for the breadcrumbs and the folder list, ready to append. */
  function render({ disabled = false, visible = null } = {}) {
    const listing = state.listing;
    if (!listing) {
      return [el("p", { class: "muted", text: state.loading ? "Opening your home folder…" : "" })];
    }
    const off = disabled || state.loading;
    const crumbs = crumbsFor(listing.path, state.homePath);
    const nav = el("nav", { class: "proj-crumbs", attrs: { "aria-label": "Folder path" } });
    crumbs.forEach((c, i) => {
      const last = i === crumbs.length - 1;
      if (i > 0) nav.append(el("span", { class: "proj-crumb-sep", attrs: { "aria-hidden": "true" }, text: "/" }));
      nav.append(
        el("button", {
          class: "proj-crumb",
          type: "button",
          id: idPrefix + "-crumb-" + i,
          text: c.label,
          attrs: last ? { "aria-current": "location" } : {},
          disabled: off,
          on: { click: () => !last && load(c.path, { focusList: true }) },
        }),
      );
    });

    const entries = Array.isArray(listing.folders) ? listing.folders : [];
    const folders = visible ? entries.filter(visible) : entries;
    const list = el("div", {
      class: "proj-folder-list",
      attrs: {
        role: "list",
        "aria-label": "Folders in " + (crumbs[crumbs.length - 1] || {}).label,
        "aria-busy": String(state.loading),
      },
      on: { keydown: listKeys },
    });
    if (!folders.length) {
      list.append(el("p", { class: "muted proj-folder-empty", text: state.loading ? "Opening…" : "No visible subfolders." }));
    }
    folders.forEach((f, i) => {
      list.append(
        el(
          "div",
          { attrs: { role: "listitem" } },
          el(
            "button",
            {
              class: "proj-folder-item",
              type: "button",
              id: idPrefix + "-folder-" + i,
              disabled: off,
              attrs: {
                "aria-label": f.name + (f.is_repo ? ", code" : "") + (f.is_project ? ", already a project" : "") + ". Open",
                "data-path": f.path,
              },
              on: { click: () => load(f.path, { focusList: true }) },
            },
            idPrefix === "proj" ? icon("folder") : null,
            el("span", { class: "proj-folder-name", text: f.name }),
            f.is_repo ? chip("code") : null,
            f.is_project ? chip("project", "accent") : null,
            el("span", { class: "proj-chevron", attrs: { "aria-hidden": "true" }, text: "▸" }),
          ),
        ),
      );
    });
    const nodes = [nav, list];
    if (listing.truncated) {
      nodes.push(el("p", { class: "hint", text: "Only the first 500 folders are listed. Paste a path to reach others." }));
    }
    return nodes;
  }

  return { state, load, render, currentLabel };
}

// ------------------------------------------------------------------------------------------------
// Stand-alone picker dialog
// ------------------------------------------------------------------------------------------------

let pickerReturnFocus = null;

function pickerDialog() {
  let dlg = document.getElementById(PICKER_ID);
  if (dlg) return dlg;
  const closeBtn = el(
    "button",
    {
      class: "btn icon sm quiet",
      type: "button",
      attrs: { "aria-label": "Close" },
      on: { click: () => dlg.close() },
    },
    icon("close"),
  );
  dlg = el(
    "dialog",
    {
      class: "dialog sheet project-dialog folder-picker-dialog",
      id: PICKER_ID,
      attrs: { "aria-labelledby": PICKER_ID + "-title" },
    },
    el("div", { class: "dialog-head" }, el("h2", { class: "dialog-title", id: PICKER_ID + "-title", text: "" }), closeBtn),
    el("div", { class: "dialog-body", id: PICKER_ID + "-body" }),
  );
  dlg.addEventListener("click", (event) => {
    if (event.target === dlg && dlg.open) dlg.close();
  });
  dlg.addEventListener("close", () => {
    const target = pickerReturnFocus;
    pickerReturnFocus = null;
    if (target && target.isConnected && typeof target.focus === "function") target.focus();
  });
  document.body.append(dlg);
  return dlg;
}

function looksLikePath(text) {
  const value = String(text || "").trim();
  return value.startsWith("/") || /^[A-Za-z]:[\\/]/.test(value) || value.startsWith("~");
}

/**
 * Open a dialog to choose a folder on the computer Eva runs on. Registered projects are offered
 * first (one tap each), then a folder browser. `onPick(path)` runs with the chosen folder.
 */
export function openFolderPickerDialog({
  title = "Choose a folder",
  startPath = "",
  confirmLabel = "Use this folder",
  onPick,
  projects = [],
} = {}) {
  const dlg = pickerDialog();
  pickerReturnFocus = document.activeElement instanceof HTMLElement ? document.activeElement : null;
  document.getElementById(PICKER_ID + "-title").textContent = title;
  const body = document.getElementById(PICKER_ID + "-body");
  const shown = (Array.isArray(projects) ? projects : []).filter((p) => p && p.folder && p.shown !== false);

  const pick = (path) => {
    const clean = String(path || "").trim();
    if (!clean) return;
    if (dlg.open) dlg.close();
    announce("Chose the folder " + clean + ".");
    if (onPick) onPick(clean);
  };

  const browser = createFolderBrowser({
    idPrefix: "fpick",
    onChange: () => render(),
    onUnauthorized: () => {
      if (dlg.open) dlg.close();
    },
    getContainer: () => body,
  });

  function render() {
    if (!body) return;
    const focusWasInside = Boolean(document.activeElement && body.contains(document.activeElement));
    const hadFocusId = focusWasInside ? document.activeElement.id : "";
    clear(body);
    body.append(el("p", { class: "muted proj-intro", text: "Folders on the computer Eva runs on." }));
    if (browser.state.error) {
      body.append(el("p", { class: "folder-pick-error", attrs: { role: "alert" }, text: browser.state.error }));
    }
    if (shown.length) {
      const chips = el("div", { class: "folder-pick-chips", attrs: { role: "list", "aria-label": "Your projects" } });
      shown.forEach((p, i) => {
        chips.append(
          el(
            "div",
            { attrs: { role: "listitem" } },
            el("button", {
              class: "folder-pick-chip",
              type: "button",
              id: "fpick-project-" + i,
              text: p.name || p.folder,
              title: p.folder,
              attrs: { "aria-label": "Use the folder of the project " + (p.name || p.folder), "data-path": p.folder },
              on: { click: () => pick(p.folder) },
            }),
          ),
        );
      });
      body.append(el("h3", { class: "proj-section-title", text: "Your projects" }), chips);
    }
    body.append(el("h3", { class: "proj-section-title", text: "Choose a folder" }), ...browser.render());
    const listing = browser.state.listing;
    const here = browser.currentLabel();
    body.append(
      el(
        "div",
        { class: "proj-add-row folder-pick-actions" },
        el("button", {
          class: "btn primary",
          type: "button",
          id: "fpick-choose",
          disabled: !listing || browser.state.loading,
          text: listing ? (confirmLabel === "Use this folder" ? "Use “" + here + "”" : confirmLabel) : confirmLabel,
          attrs: listing ? { "data-path": listing.path } : {},
          on: { click: () => listing && pick(listing.path) },
        }),
        el("button", { class: "btn quiet", type: "button", id: "fpick-cancel", text: "Cancel", on: { click: () => dlg.close() } }),
      ),
    );
    const again = hadFocusId ? document.getElementById(hadFocusId) : null;
    if (again && !again.disabled) {
      again.focus();
    } else if (focusWasInside) {
      focusFirst(body, ".proj-folder-item:not([disabled]), .proj-crumb, #fpick-choose");
    }
  }

  if (!dlg.open) dlg.showModal();
  render();
  focusFirst(body, ".proj-folder-item, .folder-pick-chip, button");
  browser.load(looksLikePath(startPath) ? String(startPath).trim() : "", { focusList: true, quiet: true });
}
