//! Local model engine commands: `eva engines`, `plan`, `install`, and `check-updates`.

use std::collections::BTreeMap;
use std::io::{self, BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::Subcommand;
use eva_engines::{
    detect, info, install, newest_assets, plan, resolve_backend, strata_choice, AssetCatalog,
    Backend, CancelToken, EngineError, EngineHost, EngineInfo, InstallOptions, InstallPlan,
    ProgressEvent, RealHost, LLAMA_REPO, LLAMA_TAG, LLAMA_TARGET, STRATA_REPO, STRATA_TAG,
};
use serde::Serialize;

use crate::{confirm_yes_no, emit_error, eva_data_dir, format_bytes, out_line, print_json, Style};

#[derive(Subcommand)]
pub(crate) enum EnginesAction {
    /// List local model engine status.
    List,

    /// List the files an engine install would download, without changing anything.
    Plan {
        /// Override the chosen backend (auto, cuda, vulkan, cpu, or metal).
        #[arg(long)]
        backend: Option<String>,
    },

    /// Download, verify, and install the local model engine.
    Install {
        /// Override the chosen backend (auto, cuda, vulkan, cpu, or metal).
        #[arg(long)]
        backend: Option<String>,

        /// Skip the confirmation prompt before downloading.
        #[arg(long, short = 'y')]
        yes: bool,
    },

    /// Check whether newer engine builds are available, without changing anything.
    CheckUpdates {
        /// Override the chosen backend (auto, cuda, vulkan, cpu, or metal).
        #[arg(long)]
        backend: Option<String>,
    },
}

#[derive(Serialize)]
struct EnginesStatusOutput {
    #[serde(flatten)]
    info: EngineInfo,
    install_dir: String,
}

#[derive(Serialize)]
struct EnginesPlanOutput {
    #[serde(flatten)]
    plan: InstallPlan,
    install_dir: String,
}

#[derive(Serialize)]
struct EnginesInstallOutput {
    backend: String,
    channel: String,
    install_dir: String,
    installed: Vec<String>,
    skipped: Vec<String>,
    strata: bool,
    notes: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
struct UpdateCheckItem {
    repo: String,
    pinned_tag: String,
    latest_tag: String,
    newer_available: bool,
    assets: Vec<UpdateAssetSummary>,
}

#[derive(Debug, Clone, Serialize)]
struct UpdateAssetSummary {
    name: String,
    size: u64,
}

#[derive(Debug, Clone, Serialize)]
struct EnginesCheckUpdatesOutput {
    backend: String,
    system: String,
    updates_available: bool,
    items: Vec<UpdateCheckItem>,
}

pub(crate) fn run_engines(
    action: Option<EnginesAction>,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let host = RealHost::new();
    let catalog = AssetCatalog::pinned();
    let data_dir = eva_data_dir();

    match action {
        None | Some(EnginesAction::List) => run_status_with(&host, &catalog, &data_dir, json, style),
        Some(EnginesAction::Plan { backend }) => {
            run_plan_with(&host, &catalog, &data_dir, backend.as_deref(), json, style)
        }
        Some(EnginesAction::Install { backend, yes }) => {
            let cancel = CancelToken::new();
            let cancel_for_signal = cancel.clone();
            let _ = ctrlc::set_handler(move || {
                cancel_for_signal.cancel();
            });
            let stdin = io::stdin();
            let is_tty = stdin.is_terminal();
            let mut reader = stdin.lock();
            run_install_with(
                &host,
                &catalog,
                &data_dir,
                backend.as_deref(),
                yes,
                is_tty,
                cancel,
                &mut reader,
                json,
                style,
            )
        }
        Some(EnginesAction::CheckUpdates { backend }) => {
            run_check_updates_with(&host, &data_dir, backend.as_deref(), json, style)
        }
    }
}

fn runtime_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("runtime").join(LLAMA_TARGET)
}

fn backend_display(raw: &str) -> String {
    raw.parse::<Backend>()
        .map(|b| b.label().to_string())
        .unwrap_or_else(|_| {
            if raw.is_empty() {
                "none".to_string()
            } else {
                raw.to_string()
            }
        })
}

pub(crate) fn run_status_with(
    host: &dyn EngineHost,
    catalog: &AssetCatalog,
    data_dir: &Path,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let engine_info = match info(host, catalog, data_dir, None) {
        Ok(i) => i,
        Err(err) => return emit_error(&err.to_string(), json, 1),
    };
    let install_dir = runtime_dir(data_dir);

    if json {
        return print_json(&EnginesStatusOutput {
            info: engine_info,
            install_dir: install_dir.to_string_lossy().into_owned(),
        });
    }

    let p = &engine_info.plan;
    let gpu_text = if p.gpu.is_empty() {
        "none detected".to_string()
    } else if !p.vendor.is_empty() {
        format!("{} ({})", p.gpu, p.vendor)
    } else {
        p.gpu.clone()
    };
    out_line(&format!("Graphics:  {gpu_text}"))?;

    if !p.supported {
        out_line(&format!("Build:     {}", style.yellow("not supported")))?;
        if !p.reason.is_empty() {
            out_line(&format!("Why:       {}", p.reason))?;
        }
    } else {
        out_line(&format!(
            "Build:     {} (llama.cpp {})",
            backend_display(&p.backend),
            p.tag
        ))?;
        if !p.reason.is_empty() {
            out_line(&format!("Why:       {}", p.reason))?;
        }
    }

    let installed_text = if !p.installed_backend.is_empty() && p.engine_ready {
        style.green(&format!(
            "{} build ready in {}",
            backend_display(&p.installed_backend),
            install_dir.display()
        ))
    } else if !p.installed_backend.is_empty() {
        style.yellow(&format!(
            "{} build recorded, but llama-server is missing from {}",
            backend_display(&p.installed_backend),
            install_dir.display()
        ))
    } else if p.engine_ready {
        style.yellow(&format!(
            "files present in {} (not verified by installer)",
            install_dir.display()
        ))
    } else {
        "not installed".to_string()
    };
    out_line(&format!("Installed: {installed_text}"))?;

    if !engine_info.engines.is_empty() {
        out_line(&format!("Engines:   {}", engine_info.engines.join(", ")))?;
    }

    for note in &p.notes {
        out_line(&format!("Note:      {note}"))?;
    }

    Ok(ExitCode::SUCCESS)
}

fn format_plan_lines(p: &InstallPlan, install_dir: &Path, style: &Style) -> Vec<String> {
    let mut lines = Vec::new();
    let gpu_text = if p.gpu.is_empty() {
        "none detected"
    } else {
        p.gpu.as_str()
    };
    lines.push(format!(
        "Build:     {} (llama.cpp {}) — graphics: {gpu_text}",
        backend_display(&p.backend),
        p.tag
    ));
    if !p.reason.is_empty() {
        lines.push(format!("Why:       {}", p.reason));
    }
    lines.push(format!("Target:    {}", install_dir.display()));

    if p.assets.is_empty() {
        lines.push("Files:     none".to_string());
    } else {
        lines.push("Files:".to_string());
        for asset in &p.assets {
            let state = if asset.installed {
                style.green("already installed")
            } else {
                "to download".to_string()
            };
            lines.push(format!(
                "  - {} ({}, {})",
                asset.name,
                format_bytes(asset.size),
                state
            ));
        }
    }

    let total_all: u64 = p.assets.iter().map(|a| a.size).sum();
    if p.download_bytes == 0 && !p.assets.is_empty() {
        lines.push(format!(
            "Total:     0 B to download ({} already installed).",
            format_bytes(total_all)
        ));
    } else {
        lines.push(format!(
            "Total:     {} to download.",
            format_bytes(p.download_bytes)
        ));
    }

    for note in &p.notes {
        lines.push(format!("Note:      {note}"));
    }
    lines
}

pub(crate) fn run_plan_with(
    host: &dyn EngineHost,
    catalog: &AssetCatalog,
    data_dir: &Path,
    backend: Option<&str>,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let planned = match plan(host, catalog, data_dir, backend) {
        Ok(p) => p,
        Err(err) => return emit_error(&err.to_string(), json, 1),
    };
    let install_dir = runtime_dir(data_dir);

    if json {
        return print_json(&EnginesPlanOutput {
            plan: planned,
            install_dir: install_dir.to_string_lossy().into_owned(),
        });
    }

    if !planned.supported {
        out_line(&format!(
            "Not supported on this computer: {}",
            planned.reason
        ))?;
        return Ok(ExitCode::SUCCESS);
    }

    for line in format_plan_lines(&planned, &install_dir, style) {
        out_line(&line)?;
    }
    Ok(ExitCode::SUCCESS)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn run_install_with<R: BufRead>(
    host: &dyn EngineHost,
    catalog: &AssetCatalog,
    data_dir: &Path,
    backend: Option<&str>,
    yes: bool,
    is_tty: bool,
    cancel: CancelToken,
    reader: &mut R,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let planned = match plan(host, catalog, data_dir, backend) {
        Ok(p) => p,
        Err(err) => return emit_error(&err.to_string(), json, 1),
    };
    let install_dir = runtime_dir(data_dir);

    if !planned.supported {
        return emit_error(&planned.reason, json, 1);
    }

    if !yes {
        if !json {
            for line in format_plan_lines(&planned, &install_dir, style) {
                out_line(&line)?;
            }
        }
        if planned.download_bytes > 0 || !planned.engine_ready {
            match confirm_yes_no("Install now? [y/N]: ", "install it", is_tty, json, reader) {
                Ok(true) => {}
                Ok(false) => {
                    out_line("Install cancelled. Nothing was changed.")?;
                    return Ok(ExitCode::SUCCESS);
                }
                Err(err) => return emit_error(err.message(), json, err.exit_code()),
            }
        }
    }

    let is_tty = io::stdout().is_terminal();
    let mut wrote_tty_line = false;
    let mut progress_io_err: Option<io::Error> = None;

    let options = InstallOptions {
        backend: backend.map(str::to_string),
        cancel: Some(cancel),
        ..InstallOptions::default()
    };

    let result = install(host, catalog, data_dir, &options, |ev| {
        if json || progress_io_err.is_some() {
            return;
        }
        if let Err(err) = render_engine_progress(&ev, is_tty, &mut wrote_tty_line) {
            progress_io_err = Some(err);
        }
    });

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
                return print_json(&EnginesInstallOutput {
                    backend: done.backend,
                    channel: done.channel,
                    install_dir: install_dir.to_string_lossy().into_owned(),
                    installed: done.installed,
                    skipped: done.skipped,
                    strata: done.strata,
                    notes: done.notes,
                });
            }
            out_line(&format!(
                "{} {} build in {}",
                style.green("Installed"),
                backend_display(&done.backend),
                install_dir.display()
            ))?;
            Ok(ExitCode::SUCCESS)
        }
        Err(EngineError::Cancelled) => emit_error(
            "Install stopped. Run `eva engines install` again to finish.",
            json,
            130,
        ),
        Err(err) => emit_error(&err.to_string(), json, 1),
    }
}

fn render_engine_progress(
    ev: &ProgressEvent,
    is_tty: bool,
    wrote_tty_line: &mut bool,
) -> io::Result<()> {
    let mut out = io::stdout().lock();
    match ev.phase.as_str() {
        "download" => {
            let asset = ev.asset.as_deref().unwrap_or("file");
            let done = ev.done.unwrap_or(0);
            let total = ev.total.unwrap_or(0);
            let counter = match (ev.index, ev.count) {
                (Some(i), Some(c)) if c > 0 => format!(" ({i} of {c})"),
                _ => String::new(),
            };
            let line = format!(
                "Downloading {asset}{counter}: {} / {}",
                format_bytes(done),
                format_bytes(total)
            );
            if is_tty {
                write!(out, "\r\x1b[K{line}")?;
                if total > 0 && done >= total {
                    writeln!(out)?;
                    *wrote_tty_line = false;
                } else {
                    *wrote_tty_line = true;
                }
            } else {
                writeln!(out, "{line}")?;
            }
            out.flush()
        }
        "extract" | "source" => {
            if *wrote_tty_line {
                writeln!(out)?;
                *wrote_tty_line = false;
            }
            writeln!(out, "{}", ev.message)?;
            out.flush()
        }
        _ => Ok(()),
    }
}

pub(crate) fn run_check_updates_with(
    host: &dyn EngineHost,
    _data_dir: &Path,
    backend: Option<&str>,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let found = detect(host);
    if !found.supported {
        return emit_error(&found.reason, json, 1);
    }
    let (chosen, _reason) = match resolve_backend(host, backend) {
        Ok(pair) => pair,
        Err(err) => return emit_error(&err.to_string(), json, 1),
    };
    let (want_strata, _notes) = strata_choice(host, chosen, found.system, None);

    let (assets, tags) = match newest_assets(host, chosen, found.system, want_strata) {
        Ok(res) => res,
        Err(err) => return emit_error(&err.to_string(), json, 1),
    };

    let mut by_repo: BTreeMap<String, Vec<UpdateAssetSummary>> = BTreeMap::new();
    for asset in assets {
        by_repo
            .entry(asset.repo.clone())
            .or_default()
            .push(UpdateAssetSummary {
                name: asset.name,
                size: asset.size,
            });
    }

    let mut items = Vec::new();
    for (repo, latest_tag) in tags {
        let pinned_tag = if repo == LLAMA_REPO {
            LLAMA_TAG.to_string()
        } else if repo == STRATA_REPO {
            STRATA_TAG.to_string()
        } else {
            String::new()
        };
        let newer_available = !pinned_tag.is_empty() && latest_tag != pinned_tag;
        let repo_assets = by_repo.remove(&repo).unwrap_or_default();
        items.push(UpdateCheckItem {
            repo,
            pinned_tag,
            latest_tag,
            newer_available,
            assets: repo_assets,
        });
    }

    let updates_available = items.iter().any(|i| i.newer_available);
    let output = EnginesCheckUpdatesOutput {
        backend: chosen.as_str().to_string(),
        system: found.system.as_str().to_string(),
        updates_available,
        items,
    };

    if json {
        return print_json(&output);
    }

    for item in &output.items {
        if item.newer_available {
            out_line(&format!(
                "{}  {} (pinned: {}, latest: {})",
                item.repo,
                style.yellow("newer build available"),
                item.pinned_tag,
                item.latest_tag
            ))?;
        } else {
            out_line(&format!(
                "{}  {} ({})",
                item.repo,
                style.green("up to date"),
                item.latest_tag
            ))?;
        }
    }

    if output.updates_available {
        out_line("Newer engine builds exist. Nothing was changed.")?;
    } else {
        out_line("Engine builds are up to date. Nothing was changed.")?;
    }

    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::io::Cursor;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use eva_engines::{Asset, CommandOutput, HttpClient, HttpError, HttpStream, System};
    use zip::write::SimpleFileOptions;
    use zip::{CompressionMethod, ZipWriter};

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "eva-cli-engines-{tag}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn sha256_hex(data: &[u8]) -> String {
        // Minimal standard SHA-256 for test fixtures only (no external dependency needed).
        const K: [u32; 64] = [
            0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
            0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
            0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
            0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
            0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
            0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
            0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
            0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
            0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
            0xc67178f2,
        ];
        let mut h: [u32; 8] = [
            0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
            0x5be0cd19,
        ];
        let mut msg = data.to_vec();
        let bit_len = (data.len() as u64) * 8;
        msg.push(0x80);
        while (msg.len() % 64) != 56 {
            msg.push(0);
        }
        msg.extend_from_slice(&bit_len.to_be_bytes());

        for chunk in msg.chunks_exact(64) {
            let mut w = [0u32; 64];
            for (i, word) in chunk.chunks_exact(4).enumerate() {
                w[i] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
            }
            for i in 16..64 {
                let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
                let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
                w[i] = w[i - 16]
                    .wrapping_add(s0)
                    .wrapping_add(w[i - 7])
                    .wrapping_add(s1);
            }
            let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
            for i in 0..64 {
                let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
                let ch = (e & f) ^ ((!e) & g);
                let temp1 = hh
                    .wrapping_add(s1)
                    .wrapping_add(ch)
                    .wrapping_add(K[i])
                    .wrapping_add(w[i]);
                let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
                let maj = (a & b) ^ (a & c) ^ (b & c);
                let temp2 = s0.wrapping_add(maj);
                hh = g;
                g = f;
                f = e;
                e = d.wrapping_add(temp1);
                d = c;
                c = b;
                b = a;
                a = temp1.wrapping_add(temp2);
            }
            for (slot, delta) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
                *slot = slot.wrapping_add(delta);
            }
        }
        let mut out = String::with_capacity(64);
        for word in h {
            out.push_str(&format!("{word:08x}"));
        }
        out
    }

    fn make_zip_bytes(file_name: &str, content: &[u8]) -> Vec<u8> {
        let mut cursor = Cursor::new(Vec::new());
        {
            let mut zip = ZipWriter::new(&mut cursor);
            let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
            zip.start_file(file_name, opts).unwrap();
            zip.write_all(content).unwrap();
            zip.finish().unwrap();
        }
        cursor.into_inner()
    }

    struct CannedHttp {
        responses: HashMap<String, (u16, Vec<u8>)>,
    }

    impl HttpClient for CannedHttp {
        fn get(
            &self,
            url: &str,
            _headers: &[(String, String)],
            _timeout: Duration,
        ) -> Result<HttpStream, HttpError> {
            match self.responses.get(url) {
                Some((status, bytes)) => {
                    let mut headers = BTreeMap::new();
                    headers.insert("content-length".to_string(), bytes.len().to_string());
                    Ok(HttpStream {
                        status: *status,
                        headers,
                        body: Box::new(Cursor::new(bytes.clone())),
                    })
                }
                None => Err(HttpError::Transport {
                    message: format!("unexpected URL: {url}"),
                }),
            }
        }
    }

    struct FakeEngineHost {
        system: System,
        arch: String,
        http: CannedHttp,
        drm_root: PathBuf,
    }

    impl FakeEngineHost {
        fn linux_cpu(drm_root: PathBuf, responses: HashMap<String, (u16, Vec<u8>)>) -> Self {
            Self {
                system: System::Linux,
                arch: "x86_64".to_string(),
                http: CannedHttp { responses },
                drm_root,
            }
        }
    }

    impl EngineHost for FakeEngineHost {
        fn system(&self) -> System {
            self.system
        }
        fn arch(&self) -> String {
            self.arch.clone()
        }
        fn which(&self, _program: &str) -> Option<PathBuf> {
            None
        }
        fn file_exists(&self, _path: &Path) -> bool {
            false
        }
        fn env_var(&self, _key: &str) -> Option<String> {
            None
        }
        fn run_command(
            &self,
            _program: &Path,
            _args: &[&str],
            _env: &[(&str, &str)],
            _timeout: Duration,
        ) -> io::Result<CommandOutput> {
            Err(io::Error::new(io::ErrorKind::NotFound, "not installed"))
        }
        fn run_command_cancellable(
            &self,
            _program: &Path,
            _args: &[&str],
            _env: &[(&str, &str)],
            _cancel: Option<&CancelToken>,
        ) -> Result<i32, EngineError> {
            Ok(0)
        }
        fn linux_drm_root(&self) -> PathBuf {
            self.drm_root.clone()
        }
        fn linux_find_vulkan_library(&self) -> bool {
            false
        }
        fn windows_display_adapters(&self) -> Vec<(String, String)> {
            Vec::new()
        }
        fn free_space(&self, _path: &Path) -> io::Result<u64> {
            Ok(50 * 1024 * 1024 * 1024)
        }
        fn http_client(&self) -> &dyn HttpClient {
            &self.http
        }
        fn fetch_retry_wait(&self) -> Duration {
            Duration::ZERO
        }
    }

    fn tiny_catalog(archive_name: &str, bytes: &[u8]) -> (AssetCatalog, Asset) {
        let digest = sha256_hex(bytes);
        let asset = Asset::new(
            LLAMA_REPO,
            LLAMA_TAG,
            archive_name,
            LLAMA_TARGET,
            digest,
            bytes.len() as u64,
        );
        let mut llama = BTreeMap::new();
        llama.insert((System::Linux, Backend::Cpu), vec![asset.clone()]);
        llama.insert((System::Linux, Backend::Vulkan), vec![asset.clone()]);
        let catalog = AssetCatalog {
            llama,
            strata: BTreeMap::new(),
            unsloth: BTreeMap::new(),
        };
        (catalog, asset)
    }

    #[test]
    fn status_and_plan_are_read_only() {
        let dir = temp_dir("plan");
        let drm = dir.join("no-drm");
        let zip_bytes = make_zip_bytes("llama-server", b"fake-binary");
        let (catalog, _asset) = tiny_catalog("llama-test-cpu.zip", &zip_bytes);
        let host = FakeEngineHost::linux_cpu(drm, HashMap::new());
        let style = Style { color: false };

        let code = run_status_with(&host, &catalog, &dir, false, &style).unwrap();
        assert_eq!(code, ExitCode::SUCCESS);

        let code = run_plan_with(&host, &catalog, &dir, None, false, &style).unwrap();
        assert_eq!(code, ExitCode::SUCCESS);
        assert!(!dir.join("runtime").exists(), "plan must not write anything");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn install_declines_on_no_and_succeeds_with_yes_and_backend_override() {
        let dir = temp_dir("install");
        let drm = dir.join("no-drm");
        let zip_bytes = make_zip_bytes("llama-server", b"fake-binary");
        let (catalog, asset) = tiny_catalog("llama-test-cpu.zip", &zip_bytes);
        let mut responses = HashMap::new();
        responses.insert(asset.download_url(), (200, zip_bytes));
        let host = FakeEngineHost::linux_cpu(drm, responses);
        let style = Style { color: false };

        // Answering "n" cancels without downloading or creating runtime files.
        let mut no_input = Cursor::new(b"n\n".to_vec());
        let code = run_install_with(
            &host,
            &catalog,
            &dir,
            None,
            false,
            false,
            CancelToken::new(),
            &mut no_input,
            false,
            &style,
        )
        .unwrap();
        assert_eq!(code, ExitCode::SUCCESS);
        assert!(!dir.join("runtime").exists());

        // Pre-cancelled token exits cleanly with 130 and writes nothing.
        let cancelled = CancelToken::new();
        cancelled.cancel();
        let mut empty_in = Cursor::new(Vec::<u8>::new());
        let code = run_install_with(
            &host,
            &catalog,
            &dir,
            Some("cpu"),
            true,
            false,
            cancelled,
            &mut empty_in,
            false,
            &style,
        )
        .unwrap();
        assert_eq!(code, ExitCode::from(130));
        assert!(!dir.join("runtime").join(LLAMA_TARGET).exists());

        // --yes installs cleanly and writes marker + unpacked binary.
        let code = run_install_with(
            &host,
            &catalog,
            &dir,
            Some("cpu"),
            true,
            false,
            CancelToken::new(),
            &mut empty_in,
            false,
            &style,
        )
        .unwrap();
        assert_eq!(code, ExitCode::SUCCESS);
        assert!(dir.join("runtime").join(LLAMA_TARGET).join("llama-server").is_file());
        assert!(dir
            .join("runtime")
            .join(LLAMA_TARGET)
            .join("llama-test-cpu.zip.installed")
            .is_file());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn check_updates_detects_newer_build_without_modifying_disk() {
        let dir = temp_dir("updates");
        let drm = dir.join("no-drm");
        let api_url = format!("https://api.github.com/repos/{LLAMA_REPO}/releases?per_page=15");
        let payload = serde_json::json!([{
            "tag_name": "b99999",
            "draft": false,
            "prerelease": false,
            "assets": [{
                "name": "llama-b99999-bin-ubuntu-x64.tar.gz",
                "size": 1024,
                "digest": format!("sha256:{}", "a".repeat(64))
            }]
        }])
        .to_string();
        let mut responses = HashMap::new();
        responses.insert(api_url, (200, payload.into_bytes()));
        let host = FakeEngineHost::linux_cpu(drm, responses);
        let style = Style { color: false };

        let code = run_check_updates_with(&host, &dir, Some("cpu"), true, &style).unwrap();
        assert_eq!(code, ExitCode::SUCCESS);
        assert!(!dir.join("updates.json").exists());
        assert!(!dir.join("runtime").exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn install_fails_without_terminal_and_writes_nothing() {
        let dir = temp_dir("install-notty");
        let drm = dir.join("no-drm");
        let zip_bytes = make_zip_bytes("llama-server", b"fake-binary");
        let (catalog, asset) = tiny_catalog("llama-test-cpu.zip", &zip_bytes);
        let mut responses = HashMap::new();
        responses.insert(asset.download_url(), (200, zip_bytes));
        let host = FakeEngineHost::linux_cpu(drm, responses);
        let style = Style { color: false };

        let mut empty_in = Cursor::new(Vec::<u8>::new());
        let code = run_install_with(
            &host,
            &catalog,
            &dir,
            Some("cpu"),
            false,
            false,
            CancelToken::new(),
            &mut empty_in,
            false,
            &style,
        )
        .unwrap();
        assert_eq!(code, ExitCode::from(2));
        assert!(!dir.join("runtime").exists());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
