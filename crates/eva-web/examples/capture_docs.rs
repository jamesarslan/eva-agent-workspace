//! Capture documentation screenshots from the `eva-web` preview server using headless Chromium.
//!
//! Run from the repository root:
//! `cargo run -p eva-web --example capture_docs`
#![forbid(unsafe_code)]

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use eva_web::docs_shots::{
    DocShot, DOC_SHOTS, MAX_DOC_IMAGE_BYTES, PHONE_HEIGHT, PHONE_WIDTH,
};
use eva_web::headless::{
    find_headless_browser, wait_for_http_ready, CdpSession, DEFAULT_SERVER_READY_TIMEOUT,
};
use eva_web::preview::{PreviewScenario, PreviewServer};
use serde_json::{json, Value};

const TOTAL_CAPTURE_TIMEOUT: Duration = Duration::from_secs(120);
const SHOT_WAIT_TIMEOUT_MS: u64 = 15_000;

const FIRST_STEPS_PHONE_SHOT: DocShot = DocShot {
    file: "first-steps-phone.png",
    view: Some("first-steps"),
    route: "#/first-steps",
    dark: false,
    width: PHONE_WIDTH,
    height: PHONE_HEIGHT,
    require_signin: false,
    verify_logo_and_no_error: false,
};

const WINDOWS_PROJECT_SHOT: DocShot = DocShot {
    file: "add-project-windows.png",
    view: Some("chat"),
    route: "#/",
    dark: false,
    width: 864,
    height: 680,
    require_signin: false,
    verify_logo_and_no_error: false,
};

fn all_doc_shots() -> Vec<&'static DocShot> {
    DOC_SHOTS
        .iter()
        .chain(std::iter::once(&FIRST_STEPS_PHONE_SHOT))
        .chain(std::iter::once(&WINDOWS_PROJECT_SHOT))
        .collect()
}

struct SigninServer {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    join: Option<thread::JoinHandle<()>>,
}

impl SigninServer {
    fn spawn() -> std::io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let addr = listener.local_addr()?;
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);

        let join = thread::spawn(move || {
            while !stop_bg.load(Ordering::SeqCst) {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                if stop_bg.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(cloned) = stream.try_clone() else {
                    continue;
                };
                let mut reader = BufReader::new(cloned);
                let mut req_line = String::new();
                if reader.read_line(&mut req_line).is_err() {
                    continue;
                }
                let target = req_line.split_whitespace().nth(1).unwrap_or("/");
                let path = target.split('?').next().unwrap_or("/");
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).is_err() || line == "\r\n" || line.is_empty() {
                        break;
                    }
                }
                let (status, ctype, body): (&str, &str, Vec<u8>) = if path == "/api/health" {
                    (
                        "200 OK",
                        "application/json; charset=utf-8",
                        br#"{"ok":true,"version":"0.11.0","bearer_auth_enforced":true}"#.to_vec(),
                    )
                } else if path.starts_with("/api/") {
                    (
                        "401 Unauthorized",
                        "application/json; charset=utf-8",
                        br#"{"error":"unauthorized"}"#.to_vec(),
                    )
                } else if let Some(asset) = eva_web::asset(path) {
                    ("200 OK", asset.content_type, asset.bytes.to_vec())
                } else {
                    ("404 Not Found", "text/plain; charset=utf-8", b"not found".to_vec())
                };
                let resp = format!(
                    "HTTP/1.1 {status}\r\n\
                     Content-Type: {ctype}\r\n\
                     Content-Length: {}\r\n\
                     Content-Security-Policy: {}\r\n\
                     X-Content-Type-Options: nosniff\r\n\
                     Cache-Control: no-store\r\n\
                     Connection: close\r\n\r\n",
                    body.len(),
                    eva_web::CSP
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.write_all(&body);
                let _ = stream.flush();
            }
        });

        Ok(Self {
            addr,
            stop,
            join: Some(join),
        })
    }

    fn stop(mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = std::net::TcpStream::connect(self.addr);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

fn wait_script_for_shot(shot: &DocShot) -> String {
    let setup_and_check = match shot.file {
        "today.png" => r##"
            await waitForState(() => {
              const page = document.querySelector('.today[aria-busy="false"]');
              return page && page.querySelector(".td-queue .td-row") &&
                page.querySelector(".td-feed .td-row") && page.textContent.includes("Sample data");
            }, "sample requests and activity");
        "##,
        "signin.png" => r##"
            await waitForState(() => {
              const v = document.getElementById("signin-view");
              const logo = document.querySelector("#signin-view svg.brand-mark-lg");
              const cmd = document.getElementById("signin-cmd-host");
              return Boolean(v && !v.hidden && logo && cmd && cmd.textContent.trim().length > 0);
            }, "sign-in card with logo");
        "##,
        "first-steps.png" | "first-steps-phone.png" => r##"
            await waitForState(() => {
              const view = document.querySelector('.first-steps-view[data-loaded="true"]');
              const h1 = document.querySelector("#main-content h1");
              const cards = document.querySelectorAll(".first-step-card");
              const modelCard = document.getElementById("first-step-model");
              return Boolean(
                view &&
                h1 &&
                h1.textContent.trim() === "First steps" &&
                view.querySelector('.setup-path [data-setup-step="server"]') &&
                view.querySelector('.setup-path [data-setup-step="1"]') &&
                view.querySelector('.setup-path [data-setup-step="2"]') &&
                view.querySelector(".setup-start") &&
                cards.length === 6 &&
                document.getElementById("first-step-work-level") &&
                document.querySelector('[data-first-steps-engine="omp"]') &&
                modelCard &&
                modelCard.dataset.state === "todo"
              );
            }, "First steps view in fresh state");
        "##,
        "add-project-windows.png" => r##"
            await waitForState(() => document.getElementById("chat-input"), "Chat view ready");
            const { openAddProjectDialog } = await import("/ui/view-projects.js");
            const home = "C:\\Users\\demo";
            const folders = ["Desktop", "dev", "Documents", "Downloads"].map(name => ({
              name, path: home + "\\" + name, is_project: false, is_repo: false
            }));
            const original = window.fetch;
            window.fetch = (input, init) => new URL(input.url || input, location.href).pathname === "/api/local/folders"
              ? Promise.resolve(Response.json({ path: home, parent: null, folders, truncated: false, windows_project_add: true }))
              : original.call(window, input, init);
            try {
              openAddProjectDialog({});
              await waitForState(() => document.getElementById("proj-paste-tip"), "Explorer copy guidance");
              document.querySelector(".proj-other-drive").open = true;
            } finally {
              window.fetch = original;
            }
        "##,
        "chat-light.png" | "chat-phone.png" => r##"
            await waitForState(() => {
              const h1 = document.querySelector("#main-content h1");
              return Boolean(
                h1 &&
                h1.textContent.trim() === "Chat" &&
                document.getElementById("chat-input") &&
                document.querySelector('.approval-card[data-approval-status="pending"]')
              );
            }, "Chat view ready");
        "##,
        "chat-dark.png" => r##"
            await waitForState(() => {
              const h1 = document.querySelector("#main-content h1");
              const logo = document.querySelector("#rail .brand svg.brand-mark");
              if (
                !h1 ||
                h1.textContent.trim() !== "Chat" ||
                !document.getElementById("chat-input") ||
                !document.querySelector('.approval-card[data-approval-status="pending"]') ||
                !logo
              ) {
                return false;
              }
              const r = logo.getBoundingClientRect();
              return r.width > 0 && r.height > 0 && document.documentElement.dataset.theme === "dark";
            }, "Chat dark view with sidebar logo");
        "##,
        "chat-approval.png" => r##"
            await waitForState(() => {
              const h1 = document.querySelector("#main-content h1");
              const group = document.getElementById("chat-approvals");
              if (group && !group.open) group.open = true;
              const card = document.querySelector('.approval-card[data-approval-status="pending"]');
              return Boolean(h1 && h1.textContent.trim() === "Chat" && card && card.getBoundingClientRect().height > 0);
            }, "Chat view with pending approval card");
            const approvalCard = document.querySelector('.approval-card[data-approval-status="pending"]');
            if (approvalCard) approvalCard.scrollIntoView({ block: "nearest" });
        "##,
        "runs.png" => r##"
            await waitForState(() => {
              const h1 = document.querySelector("#main-content h1");
              return Boolean(h1 && h1.textContent.trim() === "Runs" && document.querySelector(".run-row"));
            }, "Runs view");
        "##,
        "routines.png" => r##"
            await waitForState(() => {
              const h1 = document.querySelector("#main-content h1");
              return Boolean(
                h1 &&
                h1.textContent.trim() === "Routines" &&
                document.querySelector('.routine-card[data-routine-id="rt-morning"] .routine-row-toggle')
              );
            }, "Routines view");
            document.querySelector('.routine-card[data-routine-id="rt-morning"] .routine-row-toggle').click();
            await waitForState(() => {
              const card = document.querySelector('.routine-card[data-routine-id="rt-morning"]');
              return Boolean(
                card &&
                card.querySelector(".routine-run-item") &&
                card.querySelector(".routine-run-refused")
              );
            }, "Routines expanded row with refused step");
        "##,
        "routines-phone.png" => r##"
            await waitForState(() => {
              const h1 = document.querySelector("#main-content h1");
              return Boolean(h1 && h1.textContent.trim() === "Routines" && document.querySelector(".routine-card"));
            }, "Routines phone view");
        "##,
        "computer.png" => r##"
            await waitForState(() => {
              const h1 = document.querySelector("#main-content h1");
              return Boolean(
                h1 &&
                h1.textContent.trim() === "This computer" &&
                document.querySelector(".panel") &&
                !document.querySelector(".skeleton")
              );
            }, "This computer view");
        "##,
        "models.png" => r##"
            await waitForState(() => {
              const h1 = document.querySelector("#main-content h1");
              const defaults = document.getElementById("models-defaults");
              const chatDefault = document.getElementById("models-default-chat");
              const workDefault = document.getElementById("models-default-work");
              return Boolean(
                h1 &&
                h1.textContent.trim() === "Models" &&
                defaults &&
                !defaults.hidden &&
                chatDefault &&
                !chatDefault.textContent.includes("Loading") &&
                workDefault &&
                !workDefault.textContent.includes("Loading") &&
                document.querySelector(".models-accounts #models-other-accounts .model-account-row") &&
                document.querySelector("#models-found [data-found]") &&
                document.getElementById("models-advanced")
              );
            }, "Models view");
        "##,
        "packs.png" => r##"
            await waitForState(() => {
              const h1 = document.querySelector("#main-content h1");
              return Boolean(
                h1 &&
                h1.textContent.trim() === "What do you want to use Eva for?" &&
                document.querySelector(".pack-card")
              );
            }, "Packs view");
        "##,
        "machines.png" => r##"
            await waitForState(() => {
              const h1 = document.querySelector("#main-content h1");
              return Boolean(
                h1 &&
                h1.textContent.trim() === "Computers" &&
                document.querySelectorAll(".machine-card").length >= 2
              );
            }, "Computers view");
            const addBtn = [...document.querySelectorAll(".page-head-actions button")]
              .find((b) => b.textContent.trim() === "Add a computer");
            if (addBtn) {
              addBtn.click();
              await waitForState(() => document.querySelector("form.machine-add #machine-target"), "Add a computer form");
              document.activeElement?.blur();
            }
        "##,
        "plugins.png" => r##"
            await waitForState(() => document.querySelector(".your-plugins .your-plugin-open"), "Your apps");
            const open = [...document.querySelectorAll(".your-plugins .your-plugin-open")];
            (open.find((link) => link.getAttribute("aria-label").toLowerCase().includes("github")) || open[0]).click();
            await waitForState(() => document.querySelector(".app-rule-open"), "The page of an app");
            for (const group of ["changes", "danger"]) document.querySelector('[data-rule-of="' + group + '"] .app-rule-open').click();
            await waitForState(() => document.querySelectorAll('[data-rule-of^="tool:"]').length > 2, "The tools of an app");
            document.activeElement.blur();
        "##,
        "work-start.png" => r##"
            const selector = '[data-work-launcher="p_notes"]';
            await waitForState(() => document.querySelector(selector), "project list");
            document.querySelector(selector).click();
            await waitForState(() => document.querySelector('#work-launch-prompt') &&
              document.querySelector('[data-launcher-submit][aria-busy="false"]'), "session controls");
            const task = document.getElementById("work-launch-prompt");
            task.value = "Find out why the export includes blank notes. Add a regression test and run the relevant checks.";
            task.dispatchEvent(new Event("input", { bubbles: true }));
            task.blur();
        "##,
        "work.png" => r##"
            await waitForState(() => document.querySelector('[data-work-launcher="p_notes"]'), "project list");
            await Promise.all(document.getAnimations().filter(a => a instanceof CSSTransition)
              .map(a => a.finished.catch(() => {})));
        "##,
        "local-models.png" => r##"
            await waitForState(() => {
              const h1 = document.querySelector("#main-content h1");
              return Boolean(
                h1 &&
                h1.textContent.trim() === "Local models" &&
                document.querySelector("#local-search") &&
                document.querySelector("#local-servers .local-row") &&
                document.querySelector("#local-runtime .local-row") &&
                document.querySelector(".local-results .local-row") &&
                !document.querySelector(".skeleton")
              );
            }, "local model page");
        "##,
        "agents.png" | "agents-dark.png" => r##"
            await waitForState(() => {
              const h1 = document.querySelector(".agents-page h1");
              return Boolean(h1 && h1.textContent.trim() === "Agents" && document.querySelector(".agents-page .agent-card"));
            }, "agents ready");
        "##,
        "market.png" | "market-dark.png" => r##"
            await waitForState(() => {
              const h1 = document.querySelector(".market-page h1");
              return Boolean(
                h1 &&
                h1.textContent.trim() === "Skills" &&
                document.querySelector(".market-hub") &&
                document.querySelector(".market-card") &&
                document.querySelector(".own-skills .market-usage-row")
              );
            }, "skills ready");
        "##,
        "connections.png" => r##"
            await waitForState(() => {
              const h1 = document.querySelector(".connections-page h1");
              const webSearch = document.querySelector(".connections-page .tool-switch");
              return Boolean(
                h1 &&
                h1.textContent.trim() === "Tools" &&
                document.querySelector(".connection-entry") &&
                !document.querySelector(".connections-page .studio-loading") &&
                webSearch &&
                webSearch.textContent.includes("On")
              );
            }, "tools ready");
        "##,
        "library.png" => r##"
            await waitForState(() => {
              const h1 = document.querySelector(".library-page h1");
              return Boolean(
                h1 &&
                h1.textContent.trim() === "Library" &&
                document.querySelector(".library-hit") &&
                document.querySelector(".library-reader .library-body")
              );
            }, "library ready");
        "##,
        "usage.png" => r##"
            await waitForState(() => {
              const h1 = document.querySelector(".usage-page h1");
              return Boolean(
                h1 &&
                h1.textContent.trim() === "Usage" &&
                document.querySelector(".usage-chart svg") &&
                !document.querySelector(".usage-page .studio-loading")
              );
            }, "usage ready");
        "##,
        "settings.png" => r##"
            await waitForState(() => {
              const h1 = document.querySelector("#main-content h1");
              return Boolean(
                h1 &&
                h1.textContent.trim() === "Settings" &&
                document.querySelector("details.lane-row") &&
                document.querySelector("#settings-this-computer-panel:not([hidden]) .this-computer-row")
              );
            }, "Settings view");
        "##,
        "watch-factory.png" => r##"
            await waitForState(() => {
              const h1 = document.querySelector("#main-content h1");
              const inspector = document.querySelector(".wf-inspector");
              return Boolean(
                h1 &&
                h1.textContent.trim() === "Date filter demo" &&
                document.querySelectorAll(".wf-row").length >= 6 &&
                document.querySelector(".wf-room canvas") &&
                inspector &&
                inspector.textContent.trim().length > 0
              );
            }, "Watch factory demo view");
        "##,
        "work-session.png" => r##"
            await waitForState(() => {
              const h1 = document.querySelector(".work-session-view h1");
              return Boolean(
                h1 &&
                h1.textContent.trim().length > 0 &&
                h1.textContent.trim() !== "Work session" &&
                document.querySelector(".work-approval-card") &&
                document.querySelector(".work-question-card")
              );
            }, "Work session view");
        "##,
        "factories.png" => r##"
            await waitForState(() => {
              const h1 = document.querySelector('.factories-view[data-loaded="true"] h1');
              return Boolean(
                h1 &&
                h1.textContent.trim() === "Build" &&
                document.querySelector(".factory-card")
              );
            }, "Build view");
        "##,
        "templates.png" => r##"
            await waitForState(() => {
              const h1 = document.querySelector("#main-content h1");
              return Boolean(h1 && h1.textContent.trim() === "Templates" && document.querySelector(".template-card"));
            }, "Templates view");
        "##,
        "sessions.png" => r##"
            await waitForState(() => {
              const h1 = document.querySelector("#main-content h1");
              return Boolean(h1 && h1.textContent.trim() === "Session history" && document.querySelector(".session-row"));
            }, "Session history view");
        "##,
        "terminal.png" => r##"
            await waitForState(() => {
              const h1 = document.querySelector("#main-content h1");
              return Boolean(
                h1 &&
                h1.textContent.trim() === "Terminal" &&
                document.querySelector("#terminal-presets .terminal-preset-btn") &&
                document.getElementById("terminal-frame")
              );
            }, "Terminal view");
        "##,
        _ => r##"
            await waitForState(() => Boolean(document.querySelector("#main-content h1")), "view heading");
        "##,
    };

    let sidebar_wait = if shot.require_signin {
        ""
    } else if shot.view == Some("first-steps") {
        r##"
            await waitForState(() => {
              const oneList = document.getElementById("one-list");
              const note = oneList && oneList.querySelector(".agent-chats-note");
              const nav = document.getElementById("nav-first-steps");
              return Boolean(
                document.querySelector("#conn-mark.ok") &&
                document.getElementById("draft-bar")?.hidden !== false &&
                oneList &&
                note &&
                note.textContent.trim() === "Your chats appear here." &&
                nav &&
                !nav.hidden
              );
            }, "sidebar fresh state");
        "##
    } else {
        r##"
            await waitForState(() => {
              const oneList = document.getElementById("one-list");
              return Boolean(
                document.querySelector("#conn-mark.ok") &&
                document.getElementById("draft-bar")?.hidden !== false &&
                oneList &&
                oneList.querySelector(".chat-thread-item") &&
                !oneList.textContent.includes("Reading your chats") &&
                !document.getElementById("nav-routines")?.hidden &&
                !document.getElementById("nav-agents")?.hidden &&
                !document.getElementById("nav-factories")?.hidden
              );
            }, "sidebar one-list and used pages");
        "##
    };

    let verify_block = if shot.verify_logo_and_no_error {
        let logo_sel = if shot.require_signin {
            "#signin-view svg.brand-mark-lg"
        } else {
            "#rail .brand svg.brand-mark"
        };
        let main_sel = if shot.require_signin {
            "#signin-view"
        } else {
            "#main-content"
        };
        format!(
            r##"
            const logoSel = {logo_sel:?};
            const mainSel = {main_sel:?};
            const logoEl = document.querySelector(logoSel);
            if (!logoEl) throw new Error("logo element missing: " + logoSel);
            const logoRect = logoEl.getBoundingClientRect();
            if (!(logoRect.width > 0 && logoRect.height > 0)) {{
              throw new Error("logo has zero size: " + logoRect.width + "x" + logoRect.height);
            }}
            const mainArea = document.querySelector(mainSel);
            if (!mainArea) throw new Error("main area missing: " + mainSel);
            const errorEls = Array.from(mainArea.querySelectorAll('.notice.danger, [role="alert"]'))
              .filter((el) => !el.hidden && !el.closest("[hidden]") && el.textContent.trim().length > 0);
            if (errorEls.length > 0) {{
              throw new Error("error state in " + mainSel + ": " + errorEls.map((e) => e.textContent.trim()).join(" | "));
            }}
            check = {{
              logoSelector: logoSel,
              logoWidth: Math.round(logoRect.width * 10) / 10,
              logoHeight: Math.round(logoRect.height * 10) / 10,
              mainSelector: mainSel,
              errorCount: errorEls.length,
            }};
            "##
        )
    } else {
        String::new()
    };

    format!(
        r##"(async () => {{
          function waitForState(pred, label, maxMs = {SHOT_WAIT_TIMEOUT_MS}) {{
            return new Promise((resolve, reject) => {{
              try {{
                if (pred()) {{ resolve(true); return; }}
              }} catch (err) {{
                reject(err);
                return;
              }}
              let done = false;
              const obs = new MutationObserver(() => {{
                if (done) return;
                try {{
                  if (pred()) {{
                    done = true;
                    obs.disconnect();
                    clearTimeout(timer);
                    resolve(true);
                  }}
                }} catch (err) {{
                  done = true;
                  obs.disconnect();
                  clearTimeout(timer);
                  reject(err);
                }}
              }});
              const timer = setTimeout(() => {{
                if (done) return;
                done = true;
                obs.disconnect();
                reject(new Error("timed out waiting for " + label));
              }}, maxMs);
              obs.observe(document.documentElement, {{ childList: true, subtree: true, attributes: true }});
            }});
          }}
          {sidebar_wait}
          {setup_and_check}
          await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
          let check = null;
          {verify_block}
          return {{ ok: true, check }};
        }})()"##
    )
}

fn run_capture(browser: &str, out_dir: PathBuf, only: Option<&str>) -> Result<(), String> {
    let catalog = all_doc_shots();
    let shots: Vec<&DocShot> = match only {
        Some(name) => {
            let matched: Vec<&DocShot> = catalog
                .iter()
                .copied()
                .filter(|s| s.file == name)
                .collect();
            if matched.is_empty() {
                let available: Vec<&str> = catalog.iter().map(|s| s.file).collect();
                return Err(format!(
                    "unknown shot {name:?}; available: {}",
                    available.join(", ")
                ));
            }
            matched
        }
        None => catalog,
    };

    fs::create_dir_all(&out_dir).map_err(|err| format!("create output dir failed: {err}"))?;

    let need_preview = shots
        .iter()
        .any(|s| !s.require_signin && s.view != Some("first-steps"));
    let need_fresh_preview = shots
        .iter()
        .any(|s| !s.require_signin && s.view == Some("first-steps"));
    let need_signin = shots.iter().any(|s| s.require_signin);

    let preview_handle = if need_preview {
        let preview = PreviewServer::bind("127.0.0.1:0")
            .map_err(|err| format!("bind preview server failed: {err}"))?;
        let handle = preview.spawn();
        wait_for_http_ready(handle.addr(), "/", DEFAULT_SERVER_READY_TIMEOUT)?;
        Some(handle)
    } else {
        None
    };

    let fresh_preview_handle = if need_fresh_preview {
        let preview =
            PreviewServer::bind_with_scenario("127.0.0.1:0", PreviewScenario::ModelFoundNoLane)
                .map_err(|err| format!("bind fresh preview server failed: {err}"))?;
        let handle = preview.spawn();
        wait_for_http_ready(handle.addr(), "/", DEFAULT_SERVER_READY_TIMEOUT)?;
        Some(handle)
    } else {
        None
    };
    let signin_server = if need_signin {
        let srv = SigninServer::spawn()
            .map_err(|err| format!("bind sign-in server failed: {err}"))?;
        wait_for_http_ready(srv.addr, "/", DEFAULT_SERVER_READY_TIMEOUT)?;
        Some(srv)
    } else {
        None
    };

    let deadline = Instant::now() + TOTAL_CAPTURE_TIMEOUT;
    let mut session = CdpSession::launch(browser, deadline)?;
    // Clear origin storage before each page script boots so pagehide drafts (e.g. from work-start.png) never leak.
    session.send_command(
        "Page.addScriptToEvaluateOnNewDocument",
        json!({
            "source": "if (location.protocol === 'http:') { try { localStorage.clear(); sessionStorage.clear(); } catch (_) {} }",
        }),
        deadline,
        "clear storage before page boot",
    )?;

    let mut result = Ok(());
    for shot in shots {
        let addr = if shot.require_signin {
            signin_server.as_ref().expect("signin server spawned").addr
        } else if shot.view == Some("first-steps") {
            fresh_preview_handle
                .as_ref()
                .expect("fresh preview server spawned")
                .addr()
        } else {
            preview_handle.as_ref().expect("preview server spawned").addr()
        };
        let capture_res = capture_one_shot(&mut session, shot, addr, &out_dir, deadline);
        if let Err(err) = capture_res {
            result = Err(format!("{}: {err}", shot.file));
            break;
        }
    }

    drop(session);
    if let Some(srv) = signin_server {
        srv.stop();
    }
    if let Some(handle) = preview_handle {
        handle.stop();
    }
    if let Some(handle) = fresh_preview_handle {
        handle.stop();
    }
    result
}
fn capture_one_shot(
    session: &mut CdpSession,
    shot: &DocShot,
    addr: SocketAddr,
    out_dir: &PathBuf,
    deadline: Instant,
) -> Result<(), String> {
    // Reset to about:blank so every shot starts from a fresh page load.
    session.navigate_and_wait_dom_ready("about:blank", deadline, "navigate to about:blank")?;

    session.send_command(
        "Emulation.setDeviceMetricsOverride",
        json!({
            "width": shot.width,
            "height": shot.height,
            "deviceScaleFactor": 1,
            "mobile": shot.width < 600,
        }),
        deadline,
        "set viewport",
    )?;
    session.send_command(
        "Emulation.setEmulatedMedia",
        json!({
            "features": [{
                "name": "prefers-color-scheme",
                "value": if shot.dark { "dark" } else { "light" },
            }]
        }),
        deadline,
        "set color scheme",
    )?;

    let url = format!("http://{addr}/{}", shot.route);
    session.navigate_and_wait_dom_ready(&url, deadline, shot.file)?;

    let script = wait_script_for_shot(shot);
    let eval_val = session.eval_promise(&script, deadline, shot.file)?;

    let png = session.capture_png(deadline, shot.file)?;
    let size = png.len() as u64;
    if size > MAX_DOC_IMAGE_BYTES {
        return Err(format!(
            "is {size} bytes, which exceeds the {MAX_DOC_IMAGE_BYTES} byte limit"
        ));
    }

    let out_path = out_dir.join(shot.file);
    fs::write(&out_path, &png).map_err(|err| format!("write {} failed: {err}", out_path.display()))?;

    println!("captured {} ({} bytes)", out_path.display(), size);
    if let Some(check) = eval_val.get("check").filter(|v| !v.is_null()) {
        let logo_sel = check.get("logoSelector").and_then(Value::as_str).unwrap_or("");
        let logo_w = check.get("logoWidth").and_then(Value::as_f64).unwrap_or(0.0);
        let logo_h = check.get("logoHeight").and_then(Value::as_f64).unwrap_or(0.0);
        let main_sel = check.get("mainSelector").and_then(Value::as_str).unwrap_or("");
        let errors = check.get("errorCount").and_then(Value::as_u64).unwrap_or(0);
        println!(
            "  checked {}: logo `{}` = {}x{}px, errors in `{}` = {}",
            shot.file, logo_sel, logo_w, logo_h, main_sel, errors
        );
    }

    // Clear per-origin storage before leaving the page.
    let _ = session.eval_promise(
        "try { localStorage.clear(); sessionStorage.clear(); } catch (_) {} true",
        deadline,
        "clear storage",
    );
    Ok(())
}

fn parse_args<I: IntoIterator<Item = String>>(args: I) -> Result<(PathBuf, Option<String>), String> {
    let mut out_dir: Option<PathBuf> = None;
    let mut only: Option<String> = None;
    let mut iter = args.into_iter().skip(1);
    while let Some(arg) = iter.next() {
        if arg == "--only" {
            let val = iter
                .next()
                .ok_or_else(|| "--only requires a screenshot filename (e.g. signin.png)".to_string())?;
            only = Some(val);
        } else if let Some(val) = arg.strip_prefix("--only=") {
            if val.is_empty() {
                return Err("--only= requires a screenshot filename".to_string());
            }
            only = Some(val.to_string());
        } else if arg.starts_with('-') {
            return Err(format!("unknown flag: {arg}"));
        } else if out_dir.is_none() {
            out_dir = Some(PathBuf::from(arg));
        } else {
            return Err(format!("unexpected argument: {arg}"));
        }
    }
    Ok((out_dir.unwrap_or_else(|| PathBuf::from("docs/images")), only))
}

fn main() {
    let Some(browser) = find_headless_browser() else {
        eprintln!("No Chromium or Chrome binary found on this computer.");
        std::process::exit(1);
    };
    let (out_dir, only) = match parse_args(std::env::args()) {
        Ok(parsed) => parsed,
        Err(err) => {
            eprintln!("capture_docs: {err}");
            std::process::exit(2);
        }
    };

    if let Err(err) = run_capture(browser, out_dir, only.as_deref()) {
        eprintln!("capture_docs failed: {err}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn shot_list_has_unique_png_names() {
        let mut names = BTreeSet::new();
        for shot in all_doc_shots() {
            assert!(shot.file.ends_with(".png"), "expected .png: {}", shot.file);
            assert!(shot.route.starts_with("#/"), "expected hash route: {}", shot.route);
            assert!(names.insert(shot.file), "duplicate filename: {}", shot.file);
        }
        assert!(names.contains("first-steps.png"));
        assert!(names.contains("first-steps-phone.png"));
        assert!(names.contains("add-project-windows.png"));
    }
}
