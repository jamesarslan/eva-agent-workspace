//! Eva's web interface: plain files built into the binary.
#![forbid(unsafe_code)]

pub mod preview;
#[doc(hidden)]
pub mod docs_shots;
#[doc(hidden)]
pub mod headless;

/// A single static asset embedded into the binary.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Asset {
    pub bytes: &'static [u8],
    pub content_type: &'static str,
}

/// Strict Content-Security-Policy forbidding third-party origins and inline scripts/styles.
pub const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' data:; connect-src 'self'; manifest-src 'self'; font-src 'none'; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'";

const ASSETS: &[(&str, Asset)] = &[
    (
        "index.html",
        Asset {
            bytes: include_bytes!("../web/index.html"),
            content_type: "text/html; charset=utf-8",
        },
    ),
    (
        "ui/openrouter-browser.js",
        Asset {
            bytes: include_bytes!("../web/ui/openrouter-browser.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/openrouter-return.js",
        Asset {
            bytes: include_bytes!("../web/ui/openrouter-return.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "openrouter.html",
        Asset {
            bytes: include_bytes!("../web/openrouter.html"),
            content_type: "text/html; charset=utf-8",
        },
    ),
    (
        "css/tokens.css",
        Asset {
            bytes: include_bytes!("../web/css/tokens.css"),
            content_type: "text/css; charset=utf-8",
        },
    ),
    (
        "css/base.css",
        Asset {
            bytes: include_bytes!("../web/css/base.css"),
            content_type: "text/css; charset=utf-8",
        },
    ),
    (
        "css/components.css",
        Asset {
            bytes: include_bytes!("../web/css/components.css"),
            content_type: "text/css; charset=utf-8",
        },
    ),
    (
        "css/shell.css",
        Asset {
            bytes: include_bytes!("../web/css/shell.css"),
            content_type: "text/css; charset=utf-8",
        },
    ),
    (
        "css/rail.css",
        Asset {
            bytes: include_bytes!("../web/css/rail.css"),
            content_type: "text/css; charset=utf-8",
        },
    ),
    (
        "css/runs.css",
        Asset {
            bytes: include_bytes!("../web/css/runs.css"),
            content_type: "text/css; charset=utf-8",
        },
    ),
    (
        "css/chat.css",
        Asset {
            bytes: include_bytes!("../web/css/chat.css"),
            content_type: "text/css; charset=utf-8",
        },
    ),
    (
        "css/agent-profiles.css",
        Asset {
            bytes: include_bytes!("../web/css/agent-profiles.css"),
            content_type: "text/css; charset=utf-8",
        },
    ),
    (
        "css/models.css",
        Asset {
            bytes: include_bytes!("../web/css/models.css"),
            content_type: "text/css; charset=utf-8",
        },
    ),
    (
        "css/first-steps.css",
        Asset {
            bytes: include_bytes!("../web/css/first-steps.css"),
            content_type: "text/css; charset=utf-8",
        },
    ),
    (
        "css/plugins.css",
        Asset {
            bytes: include_bytes!("../web/css/plugins.css"),
            content_type: "text/css; charset=utf-8",
        },
    ),
    (
        "css/local.css",
        Asset {
            bytes: include_bytes!("../web/css/local.css"),
            content_type: "text/css; charset=utf-8",
        },
    ),
    (
        "css/routines.css",
        Asset {
            bytes: include_bytes!("../web/css/routines.css"),
            content_type: "text/css; charset=utf-8",
        },
    ),
    (
        "css/factories.css",
        Asset {
            bytes: include_bytes!("../web/css/factories.css"),
            content_type: "text/css; charset=utf-8",
        },
    ),
    (
        "css/templates.css",
        Asset {
            bytes: include_bytes!("../web/css/templates.css"),
            content_type: "text/css; charset=utf-8",
        },
    ),
    (
        "css/sessions.css",
        Asset {
            bytes: include_bytes!("../web/css/sessions.css"),
            content_type: "text/css; charset=utf-8",
        },
    ),
    (
        "css/projects.css",
        Asset {
            bytes: include_bytes!("../web/css/projects.css"),
            content_type: "text/css; charset=utf-8",
        },
    ),
    (
        "css/terminal.css",
        Asset {
            bytes: include_bytes!("../web/css/terminal.css"),
            content_type: "text/css; charset=utf-8",
        },
    ),
    (
        "css/work.css",
        Asset {
            bytes: include_bytes!("../web/css/work.css"),
            content_type: "text/css; charset=utf-8",
        },
    ),
    (
        "css/today.css",
        Asset {
            bytes: include_bytes!("../web/css/today.css"),
            content_type: "text/css; charset=utf-8",
        },
    ),
    (
        "css/watch.css",
        Asset {
            bytes: include_bytes!("../web/css/watch.css"),
            content_type: "text/css; charset=utf-8",
        },
    ),
    (
        "css/watch-flow.css",
        Asset {
            bytes: include_bytes!("../web/css/watch-flow.css"),
            content_type: "text/css; charset=utf-8",
        },
    ),
    (
        "css/settings-hub.css",
        Asset {
            bytes: include_bytes!("../web/css/settings-hub.css"),
            content_type: "text/css; charset=utf-8",
        },
    ),
    (
        "css/settings-messaging.css",
        Asset {
            bytes: include_bytes!("../web/css/settings-messaging.css"),
            content_type: "text/css; charset=utf-8",
        },
    ),
    (
        "ui/theme-boot.js",
        Asset {
            bytes: include_bytes!("../web/ui/theme-boot.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/dom.js",
        Asset {
            bytes: include_bytes!("../web/ui/dom.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/api.js",
        Asset {
            bytes: include_bytes!("../web/ui/api.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/components.js",
        Asset {
            bytes: include_bytes!("../web/ui/components.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/router.js",
        Asset {
            bytes: include_bytes!("../web/ui/router.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/markdown.js",
        Asset {
            bytes: include_bytes!("../web/ui/markdown.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/secrets.js",
        Asset {
            bytes: include_bytes!("../web/ui/secrets.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/view-chat.js",
        Asset {
            bytes: include_bytes!("../web/ui/view-chat.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/view-computer.js",
        Asset {
            bytes: include_bytes!("../web/ui/view-computer.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/view-first-steps.js",
        Asset {
            bytes: include_bytes!("../web/ui/view-first-steps.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/view-factories.js",
        Asset {
            bytes: include_bytes!("../web/ui/view-factories.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "css/studio.css",
        Asset {
            bytes: include_bytes!("../web/css/studio.css"),
            content_type: "text/css; charset=utf-8",
        },
    ),
    (
        "ui/studio.js",
        Asset {
            bytes: include_bytes!("../web/ui/studio.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/view-market.js",
        Asset {
            bytes: include_bytes!("../web/ui/view-market.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/companions.js",
        Asset {
            bytes: include_bytes!("../web/ui/companions.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/agent-screen.js",
        Asset {
            bytes: include_bytes!("../web/ui/agent-screen.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/view-agents.js",
        Asset {
            bytes: include_bytes!("../web/ui/view-agents.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/agent-model.js",
        Asset {
            bytes: include_bytes!("../web/ui/agent-model.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "css/agents.css",
        Asset {
            bytes: include_bytes!("../web/css/agents.css"),
            content_type: "text/css; charset=utf-8",
        },
    ),
    (
        "ui/agent-dock.js",
        Asset {
            bytes: include_bytes!("../web/ui/agent-dock.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/view-library.js",
        Asset {
            bytes: include_bytes!("../web/ui/view-library.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/screen-setup.js",
        Asset {
            bytes: include_bytes!("../web/ui/screen-setup.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/view-connections.js",
        Asset {
            bytes: include_bytes!("../web/ui/view-connections.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/routine-templates.js",
        Asset {
            bytes: include_bytes!("../web/ui/routine-templates.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/view-usage.js",
        Asset {
            bytes: include_bytes!("../web/ui/view-usage.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/vertex-accounts.js",
        Asset {
            bytes: include_bytes!("../web/ui/vertex-accounts.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/project-pane.js",
        Asset {
            bytes: include_bytes!("../web/ui/project-pane.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/device-checks.js",
        Asset {
            bytes: include_bytes!("../web/ui/device-checks.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/agent-suggestions.js",
        Asset {
            bytes: include_bytes!("../web/ui/agent-suggestions.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/agent-transfer.js",
        Asset {
            bytes: include_bytes!("../web/ui/agent-transfer.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/skills/eva-team/SKILL.md",
        Asset {
            bytes: include_bytes!("../../eva-kits/skills/eva-team/SKILL.md"),
            content_type: "text/plain; charset=utf-8",
        },
    ),
    (
        "ui/work-brief.js",
        Asset {
            bytes: include_bytes!("../web/ui/work-brief.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/work-plan.js",
        Asset {
            bytes: include_bytes!("../web/ui/work-plan.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/remote-watch.js",
        Asset {
            bytes: include_bytes!("../web/ui/remote-watch.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/view-machines.js",
        Asset {
            bytes: include_bytes!("../web/ui/view-machines.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/model-connections.js",
        Asset {
            bytes: include_bytes!("../web/ui/model-connections.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/agent-setup.js",
        Asset {
            bytes: include_bytes!("../web/ui/agent-setup.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/agent-profiles.js",
        Asset {
            bytes: include_bytes!("../web/ui/agent-profiles.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/connection-accounts.js",
        Asset {
            bytes: include_bytes!("../web/ui/connection-accounts.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/model-library.js",
        Asset {
            bytes: include_bytes!("../web/ui/model-library.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/local-models.js",
        Asset {
            bytes: include_bytes!("../web/ui/local-models.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/view-models.js",
        Asset {
            bytes: include_bytes!("../web/ui/view-models.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/view-packs.js",
        Asset {
            bytes: include_bytes!("../web/ui/view-packs.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/work-plugins.js",
        Asset {
            bytes: include_bytes!("../web/ui/work-plugins.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/openrouter-models.js",
        Asset {
            bytes: include_bytes!("../web/ui/openrouter-models.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/chat-plugins.js",
        Asset {
            bytes: include_bytes!("../web/ui/chat-plugins.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/plugin-browser.js",
        Asset {
            bytes: include_bytes!("../web/ui/plugin-browser.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/plugin-desktop.js",
        Asset {
            bytes: include_bytes!("../web/ui/plugin-desktop.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/plugin-setup.js",
        Asset {
            bytes: include_bytes!("../web/ui/plugin-setup.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/plugin-start.js",
        Asset {
            bytes: include_bytes!("../web/ui/plugin-start.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/plugin-sharing.js",
        Asset {
            bytes: include_bytes!("../web/ui/plugin-sharing.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/view-plugins.js",
        Asset {
            bytes: include_bytes!("../web/ui/view-plugins.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/view-routines.js",
        Asset {
            bytes: include_bytes!("../web/ui/view-routines.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/view-runs.js",
        Asset {
            bytes: include_bytes!("../web/ui/view-runs.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/settings-guide.js",
        Asset {
            bytes: include_bytes!("../web/ui/settings-guide.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/settings-messaging.js",
        Asset {
            bytes: include_bytes!("../web/ui/settings-messaging.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/view-settings.js",
        Asset {
            bytes: include_bytes!("../web/ui/view-settings.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/template-picker.js",
        Asset {
            bytes: include_bytes!("../web/ui/template-picker.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/template-editor.js",
        Asset {
            bytes: include_bytes!("../web/ui/template-editor.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/view-templates.js",
        Asset {
            bytes: include_bytes!("../web/ui/view-templates.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/view-sessions.js",
        Asset {
            bytes: include_bytes!("../web/ui/view-sessions.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/view-projects.js",
        Asset {
            bytes: include_bytes!("../web/ui/view-projects.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/view-terminal.js",
        Asset {
            bytes: include_bytes!("../web/ui/view-terminal.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/view-work.js",
        Asset {
            bytes: include_bytes!("../web/ui/view-work.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/watch-sources.js",
        Asset {
            bytes: include_bytes!("../web/ui/watch-sources.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/watch-flow.js",
        Asset {
            bytes: include_bytes!("../web/ui/watch-flow.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/watch-art.js",
        Asset {
            bytes: include_bytes!("../web/ui/watch-art.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/watch-automation.js",
        Asset {
            bytes: include_bytes!("../web/ui/watch-automation.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/factory-batch.js",
        Asset {
            bytes: include_bytes!("../web/ui/factory-batch.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/factory-floor.js",
        Asset {
            bytes: include_bytes!("../web/ui/factory-floor.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/view-today.js",
        Asset {
            bytes: include_bytes!("../web/ui/view-today.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/view-watch.js",
        Asset {
            bytes: include_bytes!("../web/ui/view-watch.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/folder-picker.js",
        Asset {
            bytes: include_bytes!("../web/ui/folder-picker.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/memory-remote.js",
        Asset {
            bytes: include_bytes!("../web/ui/memory-remote.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/trial-chat.js",
        Asset {
            bytes: include_bytes!("../web/ui/trial-chat.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/app.js",
        Asset {
            bytes: include_bytes!("../web/ui/app.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "favicon.svg",
        Asset {
            bytes: include_bytes!("../web/favicon.svg"),
            content_type: "image/svg+xml",
        },
    ),
    (
        "eva-180.png",
        Asset {
            bytes: include_bytes!("../web/eva-180.png"),
            content_type: "image/png",
        },
    ),
    (
        "eva-192.png",
        Asset {
            bytes: include_bytes!("../web/eva-192.png"),
            content_type: "image/png",
        },
    ),
    (
        "eva-512.png",
        Asset {
            bytes: include_bytes!("../web/eva-512.png"),
            content_type: "image/png",
        },
    ),
    (
        "manifest.webmanifest",
        Asset {
            bytes: include_bytes!("../web/manifest.webmanifest"),
            content_type: "application/manifest+json",
        },
    ),
];

/// Every embedded asset path, relative to `web/`.
pub fn asset_paths() -> Vec<&'static str> {
    ASSETS.iter().map(|(path, _)| *path).collect()
}

/// Look up an embedded web asset by request path.
///
/// Maps `""` and `"/"` to `index.html`. Refuses path traversal (`..`), backslashes,
/// NUL bytes, query strings, fragments, and empty path segments.
pub fn asset(path: &str) -> Option<Asset> {
    if path.contains('\0')
        || path.contains('\\')
        || path.contains('?')
        || path.contains('#')
        || path.contains("..")
    {
        return None;
    }

    let trimmed = path.strip_prefix('/').unwrap_or(path);
    let key = if trimmed.is_empty() {
        "index.html"
    } else {
        if trimmed.split('/').any(|seg| seg.is_empty() || seg == "." || seg == "..") {
            return None;
        }
        trimmed
    };

    ASSETS
        .iter()
        .find(|(candidate, _)| *candidate == key)
        .map(|(_, item)| *item)
}
