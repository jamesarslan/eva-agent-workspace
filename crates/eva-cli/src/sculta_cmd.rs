//! `eva sculta`: build, render, and verify one `.sculta` 3D scene in the current folder,
//! or show the short Sculta syntax guide.

mod fs_guard;
mod runner;
mod verify;

#[cfg(test)]
mod tests;

use crate::{emit_error, eva_data_dir, out_line, print_json};
use clap::Subcommand;
use fs_guard::{check_outputs, check_regular_single_link, publish_outputs, read_scene_file, ValidatedName};
use runner::{ProcessRunner, RunRequest, SystemProcessRunner};
use serde::Serialize;
use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;
use verify::{
    clip_multiline, compare_dimensions, extract_error_detail, parse_eval, parse_inspect,
    parse_lint, validate_glb, validate_obj, validate_png, LintSummary, MAX_SPEC_CHARS,
};

const SPEC_TIMEOUT: Duration = Duration::from_secs(10);
const LINT_TIMEOUT: Duration = Duration::from_secs(20);
const EVAL_TIMEOUT: Duration = Duration::from_secs(60);
const INSPECT_TIMEOUT: Duration = Duration::from_secs(20);

const MAX_JSON_STDOUT: usize = 2 * 1024 * 1024;
const MAX_SPEC_STDOUT: usize = 256 * 1024;
const MAX_STDERR: usize = 64 * 1024;

const LINT_ARGS: &[&str] = &["lint", "--no-fs", "--scene", "--json", "scene.sculta"];
const EVAL_ARGS: &[&str] = &[
    "eval",
    "--no-fs",
    "--scene",
    "--json",
    "--out",
    "scene.glb",
    "--out",
    "scene.obj",
    "--render",
    "scene.png",
    "--size",
    "768",
    "--view",
    "iso",
    "--aa",
    "scene.sculta",
];
const INSPECT_GLB_ARGS: &[&str] = &["inspect", "--json", "scene.glb"];
const INSPECT_OBJ_ARGS: &[&str] = &["inspect", "--json", "scene.obj"];
const SPEC_ARGS: &[&str] = &["spec"];

/// Built-in tiny smoke scene used by `try_once` to verify the full Sculta pipeline.
const SMOKE_SCENE: &str = "\
plinth = box(3,2,0.2,z0=0) | color(0.13,0.26,0.23)
tower = cyl(0.64,1.8,z0=0.2) | color(0.91,0.76,0.38)
roof = cone(0.83,0.08,1.06,z0=2) | color(0.67,0.12,0.06)
";

#[derive(Subcommand)]
pub(crate) enum ScultaAction {
    /// Check, build, render, and verify one `.sculta` scene in this folder.
    Build {
        /// Scene file in this folder (for example: `tower.sculta`).
        #[arg(value_name = "NAME.sculta")]
        file: String,

        /// Replace existing regular output files in this folder.
        #[arg(long)]
        replace: bool,
    },
    /// Print the short Sculta syntax guide.
    Spec,
}

#[derive(Debug, Clone, Serialize)]
struct OutputsReport {
    glb: String,
    obj: String,
    png: String,
}

#[derive(Debug, Clone, Serialize)]
struct ModelReport {
    parts: usize,
    triangles: u64,
    obj_triangles: u64,
    dimensions: [f64; 3],
    unit: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    watertight: Option<bool>,
}

#[derive(Debug, Clone, Serialize)]
struct PreviewReport {
    file: String,
    width: u32,
    height: u32,
    view: &'static str,
    antialiased: bool,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct BuildReport {
    ok: bool,
    input: String,
    outputs: OutputsReport,
    lint: LintSummary,
    model: ModelReport,
    preview: PreviewReport,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
struct SpecReport {
    ok: bool,
    spec: String,
    truncated: bool,
}

struct PipelineOutcome {
    lint: LintSummary,
    parts: usize,
    glb_triangles: u64,
    obj_triangles: u64,
    dimensions: [f64; 3],
    unit: String,
    watertight: Option<bool>,
    png_width: u32,
    png_height: u32,
    eval_warnings: Vec<String>,
}

/// Distinguishes user/input validation errors (exit 2) from runtime/build failures (exit 1).
#[derive(Debug)]
struct CmdError {
    code: u8,
    message: String,
}

impl CmdError {
    fn usage(message: impl Into<String>) -> Self {
        Self { code: 2, message: message.into() }
    }

    fn failed(message: impl Into<String>) -> Self {
        Self { code: 1, message: message.into() }
    }
}

/// Entrypoint dispatched from `main.rs`.
pub(crate) fn run(action: ScultaAction, json: bool) -> io::Result<ExitCode> {
    let data = eva_data_dir();
    let runner = SystemProcessRunner;
    match action {
        ScultaAction::Build { file, replace } => {
            let cwd = match env::current_dir() {
                Ok(dir) => dir,
                Err(err) => {
                    return emit_error(
                        &format!("Could not read current folder: {err}"),
                        json,
                        1,
                    );
                }
            };
            let exe = match resolve_executable(&data) {
                Ok(path) => path,
                Err(why) => return emit_error(&why, json, 1),
            };
            match build_with(&cwd, &file, replace, &exe, &runner) {
                Ok(report) => {
                    if json {
                        print_json(&report)
                    } else {
                        out_line(&format_build_plain(&report))?;
                        Ok(ExitCode::SUCCESS)
                    }
                }
                Err(err) => emit_error(&err.message, json, err.code),
            }
        }
        ScultaAction::Spec => {
            let exe = match resolve_executable(&data) {
                Ok(path) => path,
                Err(why) => return emit_error(&why, json, 1),
            };
            match spec_with(&exe, &runner) {
                Ok(report) => {
                    if json {
                        print_json(&report)
                    } else {
                        out_line(&format_spec_plain(&report))?;
                        Ok(ExitCode::SUCCESS)
                    }
                }
                Err(err) => emit_error(&err.message, json, err.code),
            }
        }
    }
}

/// One real end-to-end smoke check in a fresh temporary folder, for `eva batteries try`.
pub(crate) fn try_once(data: &Path) -> Result<String, String> {
    let exe = resolve_executable(data)?;
    try_once_with(&exe, &SystemProcessRunner)
}

pub(crate) fn try_once_with(
    executable: &Path,
    runner: &dyn ProcessRunner,
) -> Result<String, String> {
    let stage = tempfile::Builder::new()
        .prefix("eva-sculta-try-")
        .tempdir()
        .map_err(|err| format!("Could not create a temporary folder for Sculta: {err}"))?;
    let outcome = run_pipeline(stage.path(), SMOKE_SCENE, executable, runner)?;
    Ok(format!(
        "built and verified {} parts ({} triangles, {}x{} preview)",
        outcome.parts, outcome.glb_triangles, outcome.png_width, outcome.png_height
    ))
}

fn resolve_executable(data: &Path) -> Result<PathBuf, String> {
    validated_executable(crate::batteries::sculta::executable(data)?)
}

fn validated_executable(path: PathBuf) -> Result<PathBuf, String> {
    if !path.is_absolute() {
        return Err("Refused to run Sculta: verified executable path must be absolute.".into());
    }
    let meta = fs::symlink_metadata(&path)
        .map_err(|err| format!("Sculta executable is unavailable: {err}"))?;
    if let Err(why) = check_regular_single_link(&meta) {
        return Err(format!("Refused Sculta executable: {why}."));
    }
    Ok(path)
}

fn build_with(
    cwd: &Path,
    raw_file: &str,
    replace: bool,
    executable: &Path,
    runner: &dyn ProcessRunner,
) -> Result<BuildReport, CmdError> {
    let name = ValidatedName::parse(raw_file).map_err(CmdError::usage)?;
    let source = read_scene_file(cwd, &name).map_err(CmdError::usage)?;
    check_outputs(cwd, &name, replace).map_err(CmdError::usage)?;

    let stage = tempfile::Builder::new()
        .prefix(".eva-sculta-")
        .tempdir_in(cwd)
        .map_err(|err| {
            CmdError::failed(format!(
                "Could not create a private staging folder in this directory: {err}"
            ))
        })?;

    let outcome = run_pipeline(stage.path(), &source, executable, runner).map_err(CmdError::failed)?;

    publish_outputs(cwd, stage, &name, replace).map_err(CmdError::failed)?;

    Ok(BuildReport {
        ok: true,
        input: name.input,
        outputs: OutputsReport {
            glb: name.glb,
            obj: name.obj,
            png: name.png.clone(),
        },
        lint: outcome.lint,
        model: ModelReport {
            parts: outcome.parts,
            triangles: outcome.glb_triangles,
            obj_triangles: outcome.obj_triangles,
            dimensions: outcome.dimensions,
            unit: outcome.unit,
            watertight: outcome.watertight,
        },
        preview: PreviewReport {
            file: name.png,
            width: outcome.png_width,
            height: outcome.png_height,
            view: "iso",
            antialiased: true,
        },
        warnings: outcome.eval_warnings,
    })
}

fn run_pipeline(
    stage_dir: &Path,
    source: &str,
    executable: &Path,
    runner: &dyn ProcessRunner,
) -> Result<PipelineOutcome, String> {
    let staged_input = stage_dir.join("scene.sculta");
    fs::write(&staged_input, source.as_bytes())
        .map_err(|err| format!("Could not write staged scene file: {err}"))?;

    let lint_out = runner.run(&RunRequest {
        executable,
        args: LINT_ARGS,
        cwd: stage_dir,
        timeout: LINT_TIMEOUT,
        max_stdout: MAX_JSON_STDOUT,
        max_stderr: MAX_STDERR,
    })?;
    let lint = parse_lint(&lint_out)?;

    let eval_out = runner.run(&RunRequest {
        executable,
        args: EVAL_ARGS,
        cwd: stage_dir,
        timeout: EVAL_TIMEOUT,
        max_stdout: MAX_JSON_STDOUT,
        max_stderr: MAX_STDERR,
    })?;
    let eval = parse_eval(&eval_out)?;

    let _glb_bytes = validate_glb(&stage_dir.join("scene.glb"))?;
    let _obj_bytes = validate_obj(&stage_dir.join("scene.obj"))?;
    let (png_width, png_height, _png_bytes) = validate_png(&stage_dir.join("scene.png"))?;

    let glb_out = runner.run(&RunRequest {
        executable,
        args: INSPECT_GLB_ARGS,
        cwd: stage_dir,
        timeout: INSPECT_TIMEOUT,
        max_stdout: MAX_JSON_STDOUT,
        max_stderr: MAX_STDERR,
    })?;
    let glb_info = parse_inspect("GLB", &glb_out)?;

    let obj_out = runner.run(&RunRequest {
        executable,
        args: INSPECT_OBJ_ARGS,
        cwd: stage_dir,
        timeout: INSPECT_TIMEOUT,
        max_stdout: MAX_JSON_STDOUT,
        max_stderr: MAX_STDERR,
    })?;
    let obj_info = parse_inspect("OBJ", &obj_out)?;

    compare_dimensions(glb_info.size, obj_info.size)?;

    let parts = if eval.part_count > 0 {
        eval.part_count
    } else {
        glb_info.part_count.or(obj_info.part_count).unwrap_or(0)
    };
    let watertight = match (glb_info.watertight, obj_info.watertight, eval.all_watertight) {
        (Some(false), _, _) | (_, Some(false), _) | (_, _, Some(false)) => Some(false),
        (Some(true), Some(true), _) | (Some(true), None, Some(true)) => Some(true),
        (Some(true), None, None) => Some(true),
        (None, Some(true), _) => Some(true),
        (None, None, wt) => wt,
    };
    let unit = if !glb_info.unit.is_empty() {
        glb_info.unit
    } else {
        obj_info.unit
    };

    Ok(PipelineOutcome {
        lint,
        parts,
        glb_triangles: glb_info.tris,
        obj_triangles: obj_info.tris,
        dimensions: glb_info.size,
        unit,
        watertight,
        png_width,
        png_height,
        eval_warnings: eval.warnings,
    })
}

fn spec_with(executable: &Path, runner: &dyn ProcessRunner) -> Result<SpecReport, CmdError> {
    let stage = tempfile::Builder::new()
        .prefix("eva-sculta-spec-")
        .tempdir()
        .map_err(|err| CmdError::failed(format!("Could not create a temporary folder: {err}")))?;
    let output = runner
        .run(&RunRequest {
            executable,
            args: SPEC_ARGS,
            cwd: stage.path(),
            timeout: SPEC_TIMEOUT,
            max_stdout: MAX_SPEC_STDOUT,
            max_stderr: MAX_STDERR,
        })
        .map_err(CmdError::failed)?;

    if output.timed_out {
        return Err(CmdError::failed("Sculta spec timed out."));
    }
    if output.exit_code != Some(0) {
        return Err(CmdError::failed(format!(
            "Sculta spec failed: {}",
            extract_error_detail(&output)
        )));
    }
    let raw = String::from_utf8_lossy(&output.stdout);
    let (spec, clipped) = clip_multiline(&raw, MAX_SPEC_CHARS);
    if spec.is_empty() {
        return Err(CmdError::failed("Sculta spec returned no output."));
    }
    Ok(SpecReport {
        ok: true,
        spec,
        truncated: clipped || output.stdout_truncated,
    })
}

fn format_build_plain(report: &BuildReport) -> String {
    let mut lines = Vec::new();
    lines.push(format!(
        "Built {} -> {}, {}, {}",
        report.input, report.outputs.glb, report.outputs.obj, report.outputs.png
    ));

    if report.lint.clean {
        lines.push("Lint: clean".into());
    } else {
        let mut notes = Vec::new();
        if report.lint.finding_count > 0 {
            notes.push(format!(
                "{} {}",
                report.lint.finding_count,
                if report.lint.finding_count == 1 {
                    "finding"
                } else {
                    "findings"
                }
            ));
        }
        if report.lint.warning_count > 0 {
            notes.push(format!(
                "{} {}",
                report.lint.warning_count,
                if report.lint.warning_count == 1 {
                    "warning"
                } else {
                    "warnings"
                }
            ));
        }
        if report.lint.boolean_approximate {
            notes.push("boolean approximate".into());
        }
        if notes.is_empty() {
            lines.push("Lint: not clean (visual advice reported)".into());
        } else {
            lines.push(format!("Lint: not clean ({})", notes.join(", ")));
        }
        for finding in &report.lint.findings {
            lines.push(format!("  - [finding] {finding}"));
        }
        let omitted_findings = report
            .lint
            .finding_count
            .saturating_sub(report.lint.findings.len());
        if omitted_findings > 0 {
            lines.push(format!("  - ({omitted_findings} more findings not shown)"));
        }
        for warning in &report.lint.warnings {
            lines.push(format!("  - [warning] {warning}"));
        }
        let omitted_warnings = report
            .lint
            .warning_count
            .saturating_sub(report.lint.warnings.len());
        if omitted_warnings > 0 {
            lines.push(format!("  - ({omitted_warnings} more warnings not shown)"));
        }
    }

    let unit_suffix = if report.model.unit.is_empty() {
        String::new()
    } else {
        format!(" {}", report.model.unit)
    };
    let wt_suffix = match report.model.watertight {
        Some(true) => ", watertight",
        Some(false) => ", not watertight",
        None => "",
    };
    let parts_word = if report.model.parts == 1 { "part" } else { "parts" };
    let tris_word = if report.model.triangles == 1 {
        "triangle"
    } else {
        "triangles"
    };
    lines.push(format!(
        "Model: {} {parts_word}, {} {tris_word}, {:.3} x {:.3} x {:.3}{unit_suffix}{wt_suffix}",
        report.model.parts,
        report.model.triangles,
        report.model.dimensions[0],
        report.model.dimensions[1],
        report.model.dimensions[2],
    ));
    lines.push(format!(
        "Preview: {} ({}x{}, {}, antialiased)",
        report.preview.file, report.preview.width, report.preview.height, report.preview.view
    ));
    lines.push("Verified: GLB and OBJ reopened and matched dimensions".into());

    for warning in &report.warnings {
        lines.push(format!("Build warning: {warning}"));
    }

    lines.join("\n")
}

fn format_spec_plain(report: &SpecReport) -> String {
    if report.truncated {
        format!("{}\n\n(truncated to safety limit)", report.spec)
    } else {
        report.spec.clone()
    }
}
