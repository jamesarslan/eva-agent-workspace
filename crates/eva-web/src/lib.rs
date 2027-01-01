//! Eva's web interface: plain files built into the binary.
#![deny(unsafe_code)]

pub mod preview;
#[doc(hidden)]
pub mod docs_shots;
#[doc(hidden)]
pub mod headless;
#[doc(hidden)]
pub mod lifeline;

/// A single static asset embedded into the binary.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Asset {
    pub bytes: &'static [u8],
    pub content_type: &'static str,
}

/// Strict Content-Security-Policy forbidding third-party origins and inline scripts/styles.
pub const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' data:; media-src blob:; connect-src 'self'; manifest-src 'self'; font-src 'none'; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'";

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
        "css/approvals.css",
        Asset {
            bytes: include_bytes!("../web/css/approvals.css"),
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
        "css/model-menu.css",
        Asset {
            bytes: include_bytes!("../web/css/model-menu.css"),
            content_type: "text/css; charset=utf-8",
        },
    ),
    (
        "css/models-overview.css",
        Asset {
            bytes: include_bytes!("../web/css/models-overview.css"),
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
        "css/this-computer.css",
        Asset {
            bytes: include_bytes!("../web/css/this-computer.css"),
            content_type: "text/css; charset=utf-8",
        },
    ),
    (
        "ui/this-computer.js",
        Asset {
            bytes: include_bytes!("../web/ui/this-computer.js"),
            content_type: "text/javascript; charset=utf-8",
        },
    ),
    (
        "css/message-cards.css",
        Asset {
            bytes: include_bytes!("../web/css/message-cards.css"),
            content_type: "text/css; charset=utf-8",
        },
    ),
    (
        "css/plugin-connect.css",
        Asset {
            bytes: include_bytes!("../web/css/plugin-connect.css"),
            content_type: "text/css; charset=utf-8",
        },
    ),
    (
        "css/app-page.css",
        Asset {
            bytes: include_bytes!("../web/css/app-page.css"),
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
        "css/free-work.css",
        Asset {
            bytes: include_bytes!("../web/css/free-work.css"),
            content_type: "text/css; charset=utf-8",
        },
    ),
    (
        "css/all-sessions.css",
        Asset {
            bytes: include_bytes!("../web/css/all-sessions.css"),
            content_type: "text/css; charset=utf-8",
        },
    ),
    (
        "css/computers.css",
        Asset {
            bytes: include_bytes!("../web/css/computers.css"),
            content_type: "text/css; charset=utf-8",
        },
    ),
    (
        "css/hub.css",
        Asset {
            bytes: include_bytes!("../web/css/hub.css"),
            content_type: "text/css; charset=utf-8",
        },
    ),
    (
        "css/other-session.css",
        Asset {
            bytes: include_bytes!("../web/css/other-session.css"),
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
        "css/last-change.css",
        Asset {
            bytes: include_bytes!("../web/css/last-change.css"),
            content_type: "text/css; charset=utf-8",
        },
    ),
    (
        "ui/last-change.js",
        Asset {
            bytes: include_bytes!("../web/ui/last-change.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/visit-boot.js",
        Asset {
            bytes: include_bytes!("../web/ui/visit-boot.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/voice.js",
        Asset {
            bytes: include_bytes!("../web/ui/voice.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/voice-line.js",
        Asset {
            bytes: include_bytes!("../web/ui/voice-line.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/voice-ears.js",
        Asset {
            bytes: include_bytes!("../web/ui/voice-ears.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/voice-sound.js",
        Asset {
            bytes: include_bytes!("../web/ui/voice-sound.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/voice-worklet.js",
        Asset {
            bytes: include_bytes!("../web/ui/voice-worklet.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/visit.js",
        Asset {
            bytes: include_bytes!("../web/ui/visit.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/open-computer.js",
        Asset {
            bytes: include_bytes!("../web/ui/open-computer.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "css/voice.css",
        Asset {
            bytes: include_bytes!("../web/css/voice.css"),
            content_type: "text/css; charset=utf-8",
        },
    ),
    (
        "css/visit.css",
        Asset {
            bytes: include_bytes!("../web/css/visit.css"),
            content_type: "text/css; charset=utf-8",
        },
    ),
    (
        "ui/settings-links.js",
        Asset {
            bytes: include_bytes!("../web/ui/settings-links.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/tools-front.js",
        Asset {
            bytes: include_bytes!("../web/ui/tools-front.js"),
            content_type: "application/javascript; charset=utf-8",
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
        "ui/drafts.js",
        Asset {
            bytes: include_bytes!("../web/ui/drafts.js"),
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
        "ui/table-chart.js",
        Asset {
            bytes: include_bytes!("../web/ui/table-chart.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/math.js",
        Asset {
            bytes: include_bytes!("../web/ui/math.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/typed-keys.js",
        Asset {
            bytes: include_bytes!("../web/ui/typed-keys.js"),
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
        "css/pet.css",
        Asset {
            bytes: include_bytes!("../web/css/pet.css"),
            content_type: "text/css; charset=utf-8",
        },
    ),
    (
        "ui/pet.js",
        Asset {
            bytes: include_bytes!("../web/ui/pet.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/pet-art.js",
        Asset {
            bytes: include_bytes!("../web/ui/pet-art.js"),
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
        "ui/chat-model-button.js",
        Asset {
            bytes: include_bytes!("../web/ui/chat-model-button.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/chat-model-picker.js",
        Asset {
            bytes: include_bytes!("../web/ui/chat-model-picker.js"),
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
        "ui/app-page.js",
        Asset {
            bytes: include_bytes!("../web/ui/app-page.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/app-question.js",
        Asset {
            bytes: include_bytes!("../web/ui/app-question.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/app-rules.js",
        Asset {
            bytes: include_bytes!("../web/ui/app-rules.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/app-who.js",
        Asset {
            bytes: include_bytes!("../web/ui/app-who.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/approval-session.js",
        Asset {
            bytes: include_bytes!("../web/ui/approval-session.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/agent-life.js",
        Asset {
            bytes: include_bytes!("../web/ui/agent-life.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/chat-model-name.js",
        Asset {
            bytes: include_bytes!("../web/ui/chat-model-name.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/chat-panes.js",
        Asset {
            bytes: include_bytes!("../web/ui/chat-panes.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/one-list.js",
        Asset {
            bytes: include_bytes!("../web/ui/one-list.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/chat-pins.js",
        Asset {
            bytes: include_bytes!("../web/ui/chat-pins.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/rail.js",
        Asset {
            bytes: include_bytes!("../web/ui/rail.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/find.js",
        Asset {
            bytes: include_bytes!("../web/ui/find.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "css/chat-shell.css",
        Asset {
            bytes: include_bytes!("../web/css/chat-shell.css"),
            content_type: "text/css; charset=utf-8",
        },
    ),
    (
        "css/message-box.css",
        Asset {
            bytes: include_bytes!("../web/css/message-box.css"),
            content_type: "text/css; charset=utf-8",
        },
    ),
    (
        "ui/box-mode.js",
        Asset {
            bytes: include_bytes!("../web/ui/box-mode.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/persistent.js",
        Asset {
            bytes: include_bytes!("../web/ui/persistent.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/step-groups.js",
        Asset {
            bytes: include_bytes!("../web/ui/step-groups.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/message-box.js",
        Asset {
            bytes: include_bytes!("../web/ui/message-box.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/menu.js",
        Asset {
            bytes: include_bytes!("../web/ui/menu.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/chat-menus.js",
        Asset {
            bytes: include_bytes!("../web/ui/chat-menus.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/chat-references.js",
        Asset {
            bytes: include_bytes!("../web/ui/chat-references.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/chat-beside.js",
        Asset {
            bytes: include_bytes!("../web/ui/chat-beside.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "css/menu.css",
        Asset {
            bytes: include_bytes!("../web/css/menu.css"),
            content_type: "text/css; charset=utf-8",
        },
    ),
    (
        "ui/work-menus.js",
        Asset {
            bytes: include_bytes!("../web/ui/work-menus.js"),
            content_type: "application/javascript; charset=utf-8",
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
        "ui/sign-in-browser.js",
        Asset {
            bytes: include_bytes!("../web/ui/sign-in-browser.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/small-browser.js",
        Asset {
            bytes: include_bytes!("../web/ui/small-browser.js"),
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
        "ui/routine-phone.js",
        Asset {
            bytes: include_bytes!("../web/ui/routine-phone.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/schedule-when.js",
        Asset {
            bytes: include_bytes!("../web/ui/schedule-when.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/schedule-days.js",
        Asset {
            bytes: include_bytes!("../web/ui/schedule-days.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/chat-actions.js",
        Asset {
            bytes: include_bytes!("../web/ui/chat-actions.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/chat-attachments.js",
        Asset {
            bytes: include_bytes!("../web/ui/chat-attachments.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/file-drop.js",
        Asset {
            bytes: include_bytes!("../web/ui/file-drop.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/work-links.js",
        Asset {
            bytes: include_bytes!("../web/ui/work-links.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/chat-commands.js",
        Asset {
            bytes: include_bytes!("../web/ui/chat-commands.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/chat-history.js",
        Asset {
            bytes: include_bytes!("../web/ui/chat-history.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/chat-runs.js",
        Asset {
            bytes: include_bytes!("../web/ui/chat-runs.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/chat-streams.js",
        Asset {
            bytes: include_bytes!("../web/ui/chat-streams.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/chat-welcome.js",
        Asset {
            bytes: include_bytes!("../web/ui/chat-welcome.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/core-notes.js",
        Asset {
            bytes: include_bytes!("../web/ui/core-notes.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/site-signin.js",
        Asset {
            bytes: include_bytes!("../web/ui/site-signin.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/person-card.js",
        Asset {
            bytes: include_bytes!("../web/ui/person-card.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/routine-browser.js",
        Asset {
            bytes: include_bytes!("../web/ui/routine-browser.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/own-words.js",
        Asset {
            bytes: include_bytes!("../web/ui/own-words.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/sources.js",
        Asset {
            bytes: include_bytes!("../web/ui/sources.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/setup-steps.js",
        Asset {
            bytes: include_bytes!("../web/ui/setup-steps.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/folder-question.js",
        Asset {
            bytes: include_bytes!("../web/ui/folder-question.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/folder-card.js",
        Asset {
            bytes: include_bytes!("../web/ui/folder-card.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/routine-start.js",
        Asset {
            bytes: include_bytes!("../web/ui/routine-start.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/work-launch.js",
        Asset {
            bytes: include_bytes!("../web/ui/work-launch.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/team-card.js",
        Asset {
            bytes: include_bytes!("../web/ui/team-card.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/session-apps.js",
        Asset {
            bytes: include_bytes!("../web/ui/session-apps.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/browser-needed.js",
        Asset {
            bytes: include_bytes!("../web/ui/browser-needed.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/setup-card.js",
        Asset {
            bytes: include_bytes!("../web/ui/setup-card.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/text-diff.js",
        Asset {
            bytes: include_bytes!("../web/ui/text-diff.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/own-skills.js",
        Asset {
            bytes: include_bytes!("../web/ui/own-skills.js"),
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
        "ui/work-asking.js",
        Asset {
            bytes: include_bytes!("../web/ui/work-asking.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/work-box.js",
        Asset {
            bytes: include_bytes!("../web/ui/work-box.js"),
            content_type: "application/javascript; charset=utf-8",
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
        "ui/diagnostics.js",
        Asset {
            bytes: include_bytes!("../web/ui/diagnostics.js"),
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
        "ui/work-session.js",
        Asset {
            bytes: include_bytes!("../web/ui/work-session.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/work-copies.js",
        Asset {
            bytes: include_bytes!("../web/ui/work-copies.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/work-tidy.js",
        Asset {
            bytes: include_bytes!("../web/ui/work-tidy.js"),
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
        "ui/free-work.js",
        Asset {
            bytes: include_bytes!("../web/ui/free-work.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/session-list.js",
        Asset {
            bytes: include_bytes!("../web/ui/session-list.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/computer-names.js",
        Asset {
            bytes: include_bytes!("../web/ui/computer-names.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/hub.js",
        Asset {
            bytes: include_bytes!("../web/ui/hub.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/other-session.js",
        Asset {
            bytes: include_bytes!("../web/ui/other-session.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/other-evas.js",
        Asset {
            bytes: include_bytes!("../web/ui/other-evas.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/add-computer.js",
        Asset {
            bytes: include_bytes!("../web/ui/add-computer.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/connect-computers.js",
        Asset {
            bytes: include_bytes!("../web/ui/connect-computers.js"),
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
        "ui/account-row.js",
        Asset {
            bytes: include_bytes!("../web/ui/account-row.js"),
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
        "ui/model-edit.js",
        Asset {
            bytes: include_bytes!("../web/ui/model-edit.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/model-menu.js",
        Asset {
            bytes: include_bytes!("../web/ui/model-menu.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/model-store.js",
        Asset {
            bytes: include_bytes!("../web/ui/model-store.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/chat-notebook.js",
        Asset {
            bytes: include_bytes!("../web/ui/chat-notebook.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/chat-schedule.js",
        Asset {
            bytes: include_bytes!("../web/ui/chat-schedule.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/routine-model.js",
        Asset {
            bytes: include_bytes!("../web/ui/routine-model.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/work-model-button.js",
        Asset {
            bytes: include_bytes!("../web/ui/work-model-button.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/models-overview.js",
        Asset {
            bytes: include_bytes!("../web/ui/models-overview.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/native-presets.js",
        Asset {
            bytes: include_bytes!("../web/ui/native-presets.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/model-takeover.js",
        Asset {
            bytes: include_bytes!("../web/ui/model-takeover.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/answer-with-default.js",
        Asset {
            bytes: include_bytes!("../web/ui/answer-with-default.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/chat-programs.js",
        Asset {
            bytes: include_bytes!("../web/ui/chat-programs.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/takeover-question.js",
        Asset {
            bytes: include_bytes!("../web/ui/takeover-question.js"),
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
        "ui/sign-in-list.js",
        Asset {
            bytes: include_bytes!("../web/ui/sign-in-list.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/found-here.js",
        Asset {
            bytes: include_bytes!("../web/ui/found-here.js"),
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
        "ui/work-omp.js",
        Asset {
            bytes: include_bytes!("../web/ui/work-omp.js"),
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
        "ui/find-skill.js",
        Asset {
            bytes: include_bytes!("../web/ui/find-skill.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/plugin-desktop-apps.js",
        Asset {
            bytes: include_bytes!("../web/ui/plugin-desktop-apps.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/message-cards.js",
        Asset {
            bytes: include_bytes!("../web/ui/message-cards.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/plugin-desktop-install.js",
        Asset {
            bytes: include_bytes!("../web/ui/plugin-desktop-install.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/account-hub.js",
        Asset {
            bytes: include_bytes!("../web/ui/account-hub.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/plugin-connect.js",
        Asset {
            bytes: include_bytes!("../web/ui/plugin-connect.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/plugin-key.js",
        Asset {
            bytes: include_bytes!("../web/ui/plugin-key.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/plugin-rows.js",
        Asset {
            bytes: include_bytes!("../web/ui/plugin-rows.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/plugin-my-chrome.js",
        Asset {
            bytes: include_bytes!("../web/ui/plugin-my-chrome.js"),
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
        "ui/video-watch.js",
        Asset {
            bytes: include_bytes!("../web/ui/video-watch.js"),
            content_type: "application/javascript; charset=utf-8",
        },
    ),
    (
        "ui/settings-web-search.js",
        Asset {
            bytes: include_bytes!("../web/ui/settings-web-search.js"),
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

/// Extract the value of an HTML attribute `name="..."` inside a tag slice.
fn html_attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let mut rest = tag;
    while let Some(idx) = rest.find(name) {
        let before = &rest[..idx];
        let after = &rest[idx + name.len()..];
        if before.ends_with(|c: char| c.is_ascii_whitespace()) {
            if let Some(val_start) = after.strip_prefix("=\"") {
                return val_start.split_once('"').map(|(v, _)| v);
            }
        }
        rest = after;
    }
    None
}

/// Asset paths (e.g. `"css/tokens.css"`) of plain `/css/*.css` stylesheet links in `html`,
/// in the exact order they appear. Links with a `media` attribute are skipped.
pub fn index_css_paths(html: &str) -> Vec<&str> {
    let mut paths = Vec::new();
    let mut rest = html;
    while let Some(start) = rest.find("<link") {
        let after_open = &rest[start..];
        let Some(end) = after_open.find('>') else { break };
        let tag = &after_open[..=end];
        rest = &after_open[end + 1..];
        if html_attr(tag, "rel") != Some("stylesheet") || html_attr(tag, "media").is_some() {
            continue;
        }
        if let Some(path) = html_attr(tag, "href").and_then(|h| h.strip_prefix('/')) {
            if path.starts_with("css/") && path.ends_with(".css") && path != "css/all.css" {
                paths.push(path);
            }
        }
    }
    paths
}

/// All plain stylesheets linked by `index.html`, joined in exact link order,
/// each followed by a newline. Built once per process.
pub fn all_css() -> &'static str {
    use std::sync::LazyLock;

    static ALL: LazyLock<String> = LazyLock::new(|| {
        let html = std::str::from_utf8(asset("index.html").expect("embedded index.html").bytes)
            .expect("index.html is UTF-8");
        let parts: Vec<&str> = index_css_paths(html)
            .into_iter()
            .map(|path| {
                let bytes = asset(path)
                    .unwrap_or_else(|| panic!("index.html links missing stylesheet: {path}"))
                    .bytes;
                std::str::from_utf8(bytes)
                    .unwrap_or_else(|e| panic!("{path} is not UTF-8: {e}"))
            })
            .collect();
        let cap: usize = parts.iter().map(|s| s.len() + 1).sum();
        let mut out = String::with_capacity(cap);
        for part in parts {
            out.push_str(part);
            out.push('\n');
        }
        out
    });
    ALL.as_str()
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

    if key == "css/all.css" {
        return Some(Asset {
            bytes: all_css().as_bytes(),
            content_type: "text/css; charset=utf-8",
        });
    }

    ASSETS
        .iter()
        .find(|(candidate, _)| *candidate == key)
        .map(|(_, item)| *item)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn css_url_targets(css: &str) -> Vec<&str> {
        let lower = css.to_ascii_lowercase();
        let mut targets = Vec::new();
        let mut offset = 0;
        while let Some(rel) = lower[offset..].find("url(") {
            let pos = offset + rel;
            let prev = css[..pos].as_bytes().last().copied();
            let ident_before = prev.is_some_and(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
            let body_start = pos + 4;
            let Some(end_rel) = css[body_start..].find(')') else { break };
            offset = body_start + end_rel + 1;
            if ident_before {
                continue;
            }
            let raw = css[body_start..body_start + end_rel].trim();
            let target = raw
                .strip_prefix('"')
                .and_then(|s| s.strip_suffix('"'))
                .or_else(|| raw.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
                .unwrap_or(raw)
                .trim();
            targets.push(target);
        }
        targets
    }

    fn resolve_from_css_dir(target: &str) -> Option<String> {
        if let Some(rooted) = target.strip_prefix('/') {
            return Some(rooted.to_string());
        }
        let mut segs: Vec<&str> = vec!["css"];
        for seg in target.split('/') {
            match seg {
                "" | "." => {}
                ".." => {
                    segs.pop()?;
                }
                other => segs.push(other),
            }
        }
        Some(segs.join("/"))
    }

    #[test]
    fn all_css_joins_index_stylesheets_in_order_and_stays_safe_to_join() {
        let html = std::str::from_utf8(asset("index.html").expect("index.html").bytes)
            .expect("index.html UTF-8");

        // Every stylesheet link in index.html must be plain (no media attribute) and sit directly
        // inside css/ so joining them into css/all.css preserves order and relative url() targets.
        let mut all_stylesheet_links = 0;
        let mut rest = html;
        while let Some(start) = rest.find("<link") {
            let after_open = &rest[start..];
            let end = after_open.find('>').expect("closing > on <link>");
            let tag = &after_open[..=end];
            rest = &after_open[end + 1..];
            if html_attr(tag, "rel") == Some("stylesheet") {
                all_stylesheet_links += 1;
                assert!(
                    html_attr(tag, "media").is_none(),
                    "stylesheet link has media attribute and cannot be blindly merged: {tag}"
                );
            }
        }

        let paths = index_css_paths(html);
        assert_eq!(paths.len(), all_stylesheet_links);
        assert!(paths.len() >= 45, "expected at least 45 stylesheets, got {}", paths.len());

        let mut expected = String::new();
        for path in &paths {
            let name = path
                .strip_prefix("css/")
                .unwrap_or_else(|| panic!("stylesheet outside css/: {path}"));
            assert!(
                !name.contains('/'),
                "nested stylesheet {path} would change relative url(...) resolution from css/all.css"
            );
            let css = std::str::from_utf8(asset(path).expect("linked stylesheet").bytes)
                .unwrap_or_else(|e| panic!("{path} not UTF-8: {e}"));
            let lower = css.to_ascii_lowercase();
            assert!(!lower.contains("@charset"), "{path} must not contain @charset");
            assert!(!lower.contains("@import"), "{path} must not contain @import");

            for target in css_url_targets(css) {
                if target.is_empty() || target.starts_with('#') || target.starts_with("data:") {
                    continue;
                }
                assert!(
                    !target.starts_with("http://")
                        && !target.starts_with("https://")
                        && !target.starts_with("//"),
                    "{path} contains external url({target})"
                );
                let resolved = resolve_from_css_dir(target)
                    .unwrap_or_else(|| panic!("{path} has unresolvable url({target})"));
                assert!(
                    asset(&resolved).is_some(),
                    "{path} has url({target}) resolving to missing asset {resolved}"
                );
            }

            expected.push_str(css);
            expected.push('\n');
        }

        let joined = all_css();
        assert_eq!(joined, expected);
        assert_eq!(joined.as_ptr(), all_css().as_ptr());

        let served = asset("css/all.css").expect("css/all.css asset");
        assert_eq!(served.content_type, "text/css; charset=utf-8");
        assert_eq!(served.bytes, joined.as_bytes());
    }

    #[test]
    fn css_link_and_url_helpers_respect_media_and_relative_paths() {
        let sample = r#"
            <link rel="icon" href="favicon.svg" />
            <link rel="stylesheet" href="/css/tokens.css" />
            <link rel="stylesheet" href="/css/print.css" media="print" />
            <link rel="stylesheet" href="/css/base.css" />
        "#;
        assert_eq!(index_css_paths(sample), vec!["css/tokens.css", "css/base.css"]);
        assert_eq!(
            css_url_targets("a{background:url('../favicon.svg');mask:url(\"#m\");x:data-url(ignored)}"),
            vec!["../favicon.svg", "#m"]
        );
        assert_eq!(resolve_from_css_dir("../favicon.svg").as_deref(), Some("favicon.svg"));
        assert_eq!(resolve_from_css_dir("bg.svg").as_deref(), Some("css/bg.svg"));
    }
}
