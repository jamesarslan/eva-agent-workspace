//! `eva models`: the models to download (`list`, `get`) and the models of the accounts, which Chat
//! and Work offer in their menu (see `models_menu_cmd`).

use std::env;
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::Subcommand;
use eva_catalog::{
    CancelToken, CatalogSettings, DiskSpace, DownloadError, DownloadOptions, DownloadPhase,
    DownloadState, EngineArgsPolicy, HubToken, SystemDiskSpace, UreqHttpClient, DEFAULT_HUB,
};
use serde::Serialize;

use crate::models_menu_cmd::MenuAction;
use crate::{default_models_dir, emit_error, format_bytes, out_line, print_json, Style};

pub(crate) const HUB_TOKEN_ENV: &str = "EVA_HUB_TOKEN";

#[derive(Subcommand)]
pub(crate) enum ModelsAction {
    /// List models in the catalog.
    List {
        /// Folder where downloaded model files are stored.
        #[arg(long)]
        library: Option<PathBuf>,

        /// Path to a custom model catalog JSON file.
        #[arg(long)]
        catalog: Option<PathBuf>,

        /// Also list the models that need other hardware or more memory.
        #[arg(long)]
        all: bool,
    },

    /// Download and verify a model from the catalog.
    #[command(
        after_help = "Environment:\n  EVA_HUB_TOKEN  Access token for gated models on the model hub."
    )]
    Get {
        /// Catalog model identifier (run `eva models` to list available IDs).
        id: String,

        /// Folder where downloaded model files are stored.
        #[arg(long)]
        library: Option<PathBuf>,

        /// Path to a custom model catalog JSON file.
        #[arg(long)]
        catalog: Option<PathBuf>,

        /// Base URL of the model hub (defaults to https://huggingface.co).
        #[arg(long)]
        hub: Option<String>,
    },

    /// Measure a model server of your own for about a minute and say how many agents are good for it.
    Tune(crate::tune_cmd::TuneArgs),

    #[command(flatten)]
    Menu(MenuAction),
}

#[derive(Serialize)]
struct ModelGetOutput {
    id: String,
    label: String,
    model: String,
    folder: String,
    download_bytes: u64,
    remaining_bytes: u64,
    free_bytes: Option<u64>,
    preset_name: String,
    settings: CatalogSettings,
}

pub(crate) fn run_models_action(
    action: ModelsAction,
    parent_library: Option<&Path>,
    parent_catalog: Option<&Path>,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    match action {
        ModelsAction::Tune(args) => crate::tune_cmd::run(&args, json),
        ModelsAction::Menu(action) => crate::models_menu_cmd::run(action, json),
        ModelsAction::List { library, catalog, all } => crate::run_models(
            library.as_deref().or(parent_library),
            catalog.as_deref().or(parent_catalog),
            all,
            json,
            style,
        ),
        ModelsAction::Get {
            id,
            library,
            catalog,
            hub,
        } => {
            let effective_lib = library
                .as_deref()
                .or(parent_library)
                .map(PathBuf::from)
                .unwrap_or_else(default_models_dir);
            run_get(
                &id,
                &effective_lib,
                catalog.as_deref().or(parent_catalog),
                hub.as_deref(),
                json,
                style,
            )
        }
    }
}

fn format_rate(bytes_per_sec: u64) -> String {
    if bytes_per_sec == 0 {
        return "--".to_string();
    }
    format!("{}/s", format_bytes(bytes_per_sec))
}

fn render_progress(state: &DownloadState, is_tty: bool, wrote_tty_line: &mut bool) -> io::Result<()> {
    let line = match state.phase {
        DownloadPhase::Checking => format!(
            "Checking {}: {} / {}",
            state.file,
            format_bytes(state.done),
            format_bytes(state.total)
        ),
        DownloadPhase::Downloading => format!(
            "Downloading {}: {} / {} ({})",
            state.file,
            format_bytes(state.done),
            format_bytes(state.total),
            format_rate(state.rate)
        ),
        DownloadPhase::Done => format!(
            "Verified: {} / {}",
            format_bytes(state.done),
            format_bytes(state.total)
        ),
    };
    let mut out = io::stdout().lock();
    if is_tty {
        write!(out, "\r\x1b[K{line}")?;
        out.flush()?;
        *wrote_tty_line = true;
    } else {
        writeln!(out, "{line}")?;
        out.flush()?;
    }
    Ok(())
}

fn run_get(
    id: &str,
    library: &Path,
    catalog_path: Option<&Path>,
    hub_override: Option<&str>,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let catalog = match catalog_path {
        Some(path) => eva_catalog::load_catalog_from_path(path, None, EngineArgsPolicy::AcceptAll),
        None => eva_catalog::load_catalog(None, EngineArgsPolicy::AcceptAll),
    };
    let catalog = match catalog {
        Ok(c) => c,
        Err(err) => return emit_error(&err.to_string(), json, 1),
    };

    let entry = match eva_catalog::entry(&catalog, id) {
        Ok(e) => e,
        Err(err) => return emit_error(&err.to_string(), json, 1),
    };

    let status = match eva_catalog::installed(&entry, library) {
        Ok(s) => s,
        Err(err) => return emit_error(&err.to_string(), json, 1),
    };

    let remaining_bytes = entry.download_bytes.saturating_sub(status.have_bytes);
    let disk = SystemDiskSpace;
    let free_bytes = disk.free_bytes(library).ok();

    if !json {
        let free_text = free_bytes
            .map(format_bytes)
            .unwrap_or_else(|| "unknown".to_string());
        if status.installed {
            out_line(&format!(
                "{} ({}) is already on disk ({}); verifying files ({} free on disk).",
                entry.label,
                entry.id,
                format_bytes(entry.download_bytes),
                free_text
            ))?;
        } else if status.have_bytes > 0 {
            out_line(&format!(
                "Resuming {} ({}): {} left to download (of {}, {} already on disk), {} free on disk.",
                entry.label,
                entry.id,
                format_bytes(remaining_bytes),
                format_bytes(entry.download_bytes),
                format_bytes(status.have_bytes),
                free_text
            ))?;
        } else {
            out_line(&format!(
                "Downloading {} ({}): {} to download, {} free on disk.",
                entry.label,
                entry.id,
                format_bytes(remaining_bytes),
                free_text
            ))?;
        }
    }

    let token = env::var(HUB_TOKEN_ENV)
        .ok()
        .map(HubToken::new)
        .filter(|t| !t.is_empty());

    let cancel = CancelToken::new();
    let cancel_for_signal = cancel.clone();
    let _ = ctrlc::set_handler(move || {
        cancel_for_signal.cancel();
    });

    let hub_base = hub_override.unwrap_or(DEFAULT_HUB);
    let opts = DownloadOptions {
        token: token.as_ref(),
        cancel: Some(cancel),
        hub_base,
        ..DownloadOptions::default()
    };

    let client = UreqHttpClient::new();
    let is_tty = io::stdout().is_terminal();
    let mut wrote_tty_line = false;
    let mut progress_io_err: Option<io::Error> = None;

    let result = eva_catalog::download_entry_with(
        &entry,
        library,
        &opts,
        &client,
        &disk,
        |state| {
            if json || progress_io_err.is_some() {
                return;
            }
            if let Err(err) = render_progress(&state, is_tty, &mut wrote_tty_line) {
                progress_io_err = Some(err);
            }
        },
    );

    if wrote_tty_line {
        let mut out = io::stdout().lock();
        let _ = writeln!(out);
        let _ = out.flush();
    }

    if let Some(err) = progress_io_err {
        return Err(err);
    }

    match result {
        Ok(done) => {
            if json {
                return print_json(&ModelGetOutput {
                    id: done.id,
                    label: entry.label,
                    model: done.model,
                    folder: done.folder,
                    download_bytes: entry.download_bytes,
                    remaining_bytes,
                    free_bytes,
                    preset_name: done.preset_name,
                    settings: done.settings,
                });
            }
            out_line(&format!(
                "{} {}",
                style.green("Saved and verified:"),
                done.model
            ))?;
            Ok(ExitCode::SUCCESS)
        }
        Err(DownloadError::Cancelled) => {
            emit_error(
                "Download stopped. Run the same command again to resume where it stopped.",
                json,
                130,
            )
        }
        Err(err) => emit_error(&err.to_string(), json, 1),
    }
}
