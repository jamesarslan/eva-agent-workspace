use super::fs_guard::{ValidatedName, MAX_INPUT_BYTES};
use super::runner::{ProcessRunner, RunOutput, RunRequest, SystemProcessRunner};
use super::verify::compare_dimensions;
use super::{
    build_with, format_build_plain, format_spec_plain, spec_with, try_once_with,
    validated_executable, EVAL_ARGS, INSPECT_GLB_ARGS, INSPECT_OBJ_ARGS, LINT_ARGS, SMOKE_SCENE,
    SPEC_ARGS,
};
use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

fn synthetic_glb() -> Vec<u8> {
    let json_chunk = br#"{"asset":{"version":"2.0"}} "#; // 28 bytes (4-byte aligned)
    let total_len = (12 + 8 + json_chunk.len()) as u32;
    let mut out = Vec::with_capacity(total_len as usize);
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&total_len.to_le_bytes());
    out.extend_from_slice(&(json_chunk.len() as u32).to_le_bytes());
    out.extend_from_slice(b"JSON");
    out.extend_from_slice(json_chunk);
    out
}

fn synthetic_obj() -> Vec<u8> {
    b"# synthetic scene\nv 0 0 0\nv 3 0 0\nv 0 2 0\nf 1 2 3\n".to_vec()
}

fn synthetic_png(width: u32, height: u32) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    // IHDR chunk (length 13)
    out.extend_from_slice(&13u32.to_be_bytes());
    out.extend_from_slice(b"IHDR");
    out.extend_from_slice(&width.to_be_bytes());
    out.extend_from_slice(&height.to_be_bytes());
    out.extend_from_slice(&[8, 6, 0, 0, 0]); // bit depth, color type, compression, filter, interlace
    out.extend_from_slice(&[0, 0, 0, 0]); // synthetic CRC
    // IEND chunk
    out.extend_from_slice(&0u32.to_be_bytes());
    out.extend_from_slice(b"IEND");
    out.extend_from_slice(&[0xae, 0x42, 0x60, 0x82]);
    out
}

fn ok_json(text: &str) -> RunOutput {
    RunOutput {
        exit_code: Some(0),
        stdout: text.as_bytes().to_vec(),
        stderr: Vec::new(),
        stdout_truncated: false,
        stderr_truncated: false,
        timed_out: false,
    }
}

struct RecordedCall {
    executable: PathBuf,
    args: Vec<String>,
    cwd: PathBuf,
}

type StepFn = Box<dyn Fn(&RunRequest<'_>) -> Result<RunOutput, String> + Send>;

struct FakeRunner {
    steps: Mutex<VecDeque<StepFn>>,
    calls: Mutex<Vec<RecordedCall>>,
}

impl FakeRunner {
    fn new(steps: Vec<StepFn>) -> Self {
        Self {
            steps: Mutex::new(steps.into()),
            calls: Mutex::new(Vec::new()),
        }
    }

    fn calls(&self) -> Vec<RecordedCall> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .map(|c| RecordedCall {
                executable: c.executable.clone(),
                args: c.args.clone(),
                cwd: c.cwd.clone(),
            })
            .collect()
    }
}

impl ProcessRunner for FakeRunner {
    fn run(&self, req: &RunRequest<'_>) -> Result<RunOutput, String> {
        self.calls.lock().unwrap().push(RecordedCall {
            executable: req.executable.to_path_buf(),
            args: req.args.iter().map(|s| (*s).to_string()).collect(),
            cwd: req.cwd.to_path_buf(),
        });
        let step = self
            .steps
            .lock()
            .unwrap()
            .pop_front()
            .expect("unexpected extra process invocation in FakeRunner");
        step(req)
    }
}

fn step_returning(out: RunOutput) -> StepFn {
    Box::new(move |_| Ok(out.clone()))
}

fn step_writing_outputs(
    glb: Option<Vec<u8>>,
    obj: Option<Vec<u8>>,
    png: Option<Vec<u8>>,
    out: RunOutput,
) -> StepFn {
    Box::new(move |req| {
        if let Some(bytes) = &glb {
            fs::write(req.cwd.join("scene.glb"), bytes).unwrap();
        }
        if let Some(bytes) = &obj {
            fs::write(req.cwd.join("scene.obj"), bytes).unwrap();
        }
        if let Some(bytes) = &png {
            fs::write(req.cwd.join("scene.png"), bytes).unwrap();
        }
        Ok(out.clone())
    })
}

fn clean_lint_json() -> &'static str {
    r#"{"clean":true,"findings":[],"warnings":[],"contacts":[{"a":"plinth","b":"tower"}],"boolean_approximate":false}"#
}

fn clean_eval_json() -> &'static str {
    r#"{"ok":true,"parts":{"plinth":{"watertight":true,"tris":12,"size":[3,2,0.2]},"tower":{"watertight":true,"tris":128,"size":[1.28,1.28,1.8]},"roof":{"watertight":true,"tris":120,"size":[1.66,1.66,1.06]}},"warnings":[],"text":"VERBOSE_RAW_EVAL_TEXT_MUST_NOT_LEAK"}"#
}

fn inspect_glb_json() -> &'static str {
    r#"{"ok":true,"invariants":{"tris":260,"watertight":true,"size":[3.0,2.0,3.059999942],"faces":260},"parts":["plinth","tower","roof"],"unit":"m","text":"VERBOSE_RAW_GLB_TEXT_MUST_NOT_LEAK"}"#
}

fn inspect_obj_json() -> &'static str {
    r#"{"ok":true,"invariants":{"tris":260,"watertight":true,"size":[3.0,2.0,3.06],"faces":190},"parts":["plinth","tower","roof"],"unit":"m","text":"VERBOSE_RAW_OBJ_TEXT_MUST_NOT_LEAK"}"#
}

fn happy_runner() -> FakeRunner {
    FakeRunner::new(vec![
        step_returning(ok_json(clean_lint_json())),
        step_writing_outputs(
            Some(synthetic_glb()),
            Some(synthetic_obj()),
            Some(synthetic_png(768, 768)),
            ok_json(clean_eval_json()),
        ),
        step_returning(ok_json(inspect_glb_json())),
        step_returning(ok_json(inspect_obj_json())),
    ])
}

fn dummy_exe() -> PathBuf {
    #[cfg(windows)]
    {
        PathBuf::from(r"C:\synthetic\sculta.exe")
    }
    #[cfg(not(windows))]
    {
        PathBuf::from("/synthetic/sculta")
    }
}

#[test]
fn filename_guard_accepts_safe_names_and_single_dot_slash() {
    let a = ValidatedName::parse("tower.sculta").unwrap();
    assert_eq!(a.input, "tower.sculta");
    assert_eq!(a.stem, "tower");
    assert_eq!(a.outputs(), ["tower.glb", "tower.obj", "tower.png"]);

    let b = ValidatedName::parse("./desk-lamp_v2.1.sculta").unwrap();
    assert_eq!(b.input, "desk-lamp_v2.1.sculta");
    assert_eq!(b.stem, "desk-lamp_v2.1");
    assert_eq!(
        b.outputs(),
        ["desk-lamp_v2.1.glb", "desk-lamp_v2.1.obj", "desk-lamp_v2.1.png"]
    );
}

#[test]
fn filename_guard_rejects_traversal_hidden_drives_devices_commas_and_control_chars() {
    let rejected = [
        "",
        "tower",
        "tower.SCULTA",
        ".sculta",
        ".hidden.sculta",
        "./.hidden.sculta",
        "././tower.sculta",
        "../tower.sculta",
        "./../tower.sculta",
        "sub/tower.sculta",
        "/tmp/tower.sculta",
        r"sub\tower.sculta",
        "C:tower.sculta",
        r"C:\tower.sculta",
        "tower.sculta:stream",
        "a.sculta,b.sculta",
        "a.sculta;b.sculta",
        "-flag.sculta",
        "tower..v2.sculta",
        "tower..sculta",
        " tower.sculta",
        "tower.sculta ",
        "my tower.sculta",
        "con.sculta",
        "CON.sculta",
        "nul.sculta",
        "prn.v1.sculta",
        "aux.sculta",
        "COM1.sculta",
        "lpt9.sculta",
        "tower\0.sculta",
        "tower\n.sculta",
        "tower\u{202e}.sculta",
    ];
    for case in rejected {
        assert!(
            ValidatedName::parse(case).is_err(),
            "expected rejection for {case:?}"
        );
    }
    let long_name = format!("{}.sculta", "a".repeat(200));
    assert!(ValidatedName::parse(&long_name).is_err());
}

#[test]
fn happy_path_build_runs_exact_v051_flags_verifies_and_publishes_outputs() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("tower.sculta"), SMOKE_SCENE).unwrap();
    let exe = dummy_exe();
    let runner = happy_runner();

    let report = build_with(dir.path(), "./tower.sculta", false, &exe, &runner).unwrap();
    assert!(report.ok);
    assert_eq!(report.input, "tower.sculta");
    assert!(report.lint.clean);
    assert_eq!(report.model.parts, 3);
    assert_eq!(report.model.triangles, 260);
    assert_eq!(report.model.obj_triangles, 260);
    assert_eq!(report.preview.width, 768);
    assert_eq!(report.preview.height, 768);

    // Verify all 3 outputs were published cleanly and staging dir was cleaned up.
    assert_eq!(fs::read(dir.path().join("tower.glb")).unwrap(), synthetic_glb());
    assert_eq!(fs::read(dir.path().join("tower.obj")).unwrap(), synthetic_obj());
    assert_eq!(
        fs::read(dir.path().join("tower.png")).unwrap(),
        synthetic_png(768, 768)
    );
    let entries: Vec<String> = fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(entries.len(), 4, "no leftover staging folder: {entries:?}");

    // Verify exact flags, isolated temp cwd, and fixed filenames.
    let calls = runner.calls();
    assert_eq!(calls.len(), 4);
    assert_eq!(calls[0].args, LINT_ARGS);
    assert_eq!(calls[1].args, EVAL_ARGS);
    assert_eq!(calls[2].args, INSPECT_GLB_ARGS);
    assert_eq!(calls[3].args, INSPECT_OBJ_ARGS);
    for call in &calls {
        assert_eq!(call.executable, exe);
        assert_ne!(call.cwd, dir.path());
        assert_eq!(call.cwd.parent(), Some(dir.path()));
    }

    // Verify plain output and JSON stay compact and never leak verbose raw text fields.
    let plain = format_build_plain(&report);
    assert!(plain.contains("Built tower.sculta -> tower.glb, tower.obj, tower.png"));
    assert!(plain.contains("Lint: clean"));
    assert!(plain.contains("3 parts, 260 triangles, 3.000 x 2.000 x 3.060 m, watertight"));
    assert!(plain.contains("768x768, iso, antialiased"));
    assert!(!plain.contains("VERBOSE_RAW_"));

    let json = serde_json::to_string(&report).unwrap();
    assert!(!json.contains("VERBOSE_RAW_"));
}

#[test]
fn non_clean_lint_reports_bounded_advice_and_never_declares_clean() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("lamp.sculta"), SMOKE_SCENE).unwrap();

    let findings: Vec<serde_json::Value> = (1..=12)
        .map(|i| {
            serde_json::json!({
                "severity": "warn",
                "code": format!("GAP_{i}"),
                "part": "shade",
                "message": format!("\x1b[31mPart gap #{i}\x1b[0m between shade and stem")
            })
        })
        .collect();
    let lint_json = serde_json::json!({
        "clean": false,
        "findings": findings,
        "warnings": ["small overlap on base"],
        "contacts": [],
        "boolean_approximate": true
    })
    .to_string();

    let runner = FakeRunner::new(vec![
        step_returning(RunOutput {
            exit_code: Some(1), // Even if linter exits 1 for visual findings, valid lint JSON proceeds.
            stdout: lint_json.into_bytes(),
            stderr: Vec::new(),
            stdout_truncated: false,
            stderr_truncated: false,
            timed_out: false,
        }),
        step_writing_outputs(
            Some(synthetic_glb()),
            Some(synthetic_obj()),
            Some(synthetic_png(768, 768)),
            ok_json(clean_eval_json()),
        ),
        step_returning(ok_json(inspect_glb_json())),
        step_returning(ok_json(inspect_obj_json())),
    ]);

    let report = build_with(dir.path(), "lamp.sculta", false, &dummy_exe(), &runner).unwrap();
    assert!(!report.lint.clean);
    assert_eq!(report.lint.finding_count, 12);
    assert_eq!(report.lint.findings.len(), 8);
    assert_eq!(report.lint.warning_count, 1);
    assert!(report.lint.boolean_approximate);

    let plain = format_build_plain(&report);
    assert!(!plain.contains("Lint: clean"));
    assert!(plain.contains("Lint: not clean (12 findings, 1 warning, boolean approximate)"));
    assert!(plain.contains("4 more findings not shown"));
    assert!(!plain.contains("\x1b[31m"), "ANSI escapes must be stripped");
}

#[test]
fn lint_clean_true_with_warnings_or_boolean_approximate_is_never_declared_clean() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("cut.sculta"), SMOKE_SCENE).unwrap();

    let lint_json = r#"{"clean":true,"findings":[],"warnings":[],"contacts":[],"boolean_approximate":true}"#;
    let runner = FakeRunner::new(vec![
        step_returning(ok_json(lint_json)),
        step_writing_outputs(
            Some(synthetic_glb()),
            Some(synthetic_obj()),
            Some(synthetic_png(768, 768)),
            ok_json(clean_eval_json()),
        ),
        step_returning(ok_json(inspect_glb_json())),
        step_returning(ok_json(inspect_obj_json())),
    ]);

    let report = build_with(dir.path(), "cut.sculta", false, &dummy_exe(), &runner).unwrap();
    assert!(!report.lint.clean);
    assert!(format_build_plain(&report).contains("Lint: not clean (boolean approximate)"));
}

#[test]
fn existing_outputs_refused_without_replace_and_overwritten_with_replace() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("tower.sculta"), SMOKE_SCENE).unwrap();
    fs::write(dir.path().join("tower.glb"), b"OLD_GLB").unwrap();

    // Without --replace: fails before starting Sculta and preserves OLD_GLB.
    let idle_runner = FakeRunner::new(vec![]);
    let err = build_with(dir.path(), "tower.sculta", false, &dummy_exe(), &idle_runner)
        .unwrap_err();
    assert_eq!(err.code, 2);
    assert!(err.message.contains("--replace"));
    assert!(idle_runner.calls().is_empty());
    assert_eq!(fs::read(dir.path().join("tower.glb")).unwrap(), b"OLD_GLB");

    // With --replace: succeeds and replaces regular output cleanly.
    let runner = happy_runner();
    let report = build_with(dir.path(), "tower.sculta", true, &dummy_exe(), &runner).unwrap();
    assert!(report.ok);
    assert_eq!(fs::read(dir.path().join("tower.glb")).unwrap(), synthetic_glb());
}

#[test]
fn failures_preserve_existing_outputs_even_with_replace() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("tower.sculta"), SMOKE_SCENE).unwrap();
    fs::write(dir.path().join("tower.glb"), b"KEEP_GLB").unwrap();
    fs::write(dir.path().join("tower.obj"), b"KEEP_OBJ").unwrap();
    fs::write(dir.path().join("tower.png"), b"KEEP_PNG").unwrap();

    // Failure at inspect step (dimension mismatch): all 3 existing files stay intact.
    let bad_obj_inspect = r#"{"ok":true,"invariants":{"tris":260,"watertight":true,"size":[3.0,2.0,9.50]},"parts":["plinth"],"unit":"m"}"#;
    let runner = FakeRunner::new(vec![
        step_returning(ok_json(clean_lint_json())),
        step_writing_outputs(
            Some(synthetic_glb()),
            Some(synthetic_obj()),
            Some(synthetic_png(768, 768)),
            ok_json(clean_eval_json()),
        ),
        step_returning(ok_json(inspect_glb_json())),
        step_returning(ok_json(bad_obj_inspect)),
    ]);

    let err = build_with(dir.path(), "tower.sculta", true, &dummy_exe(), &runner).unwrap_err();
    assert_eq!(err.code, 1);
    assert!(err.message.contains("disagree on Z"));
    assert_eq!(fs::read(dir.path().join("tower.glb")).unwrap(), b"KEEP_GLB");
    assert_eq!(fs::read(dir.path().join("tower.obj")).unwrap(), b"KEEP_OBJ");
    assert_eq!(fs::read(dir.path().join("tower.png")).unwrap(), b"KEEP_PNG");
}

#[test]
fn lint_syntax_error_aborts_before_eval_and_clips_ansi_error() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("bad.sculta"), "broken = ???").unwrap();

    let huge_stderr = format!("\x1b[31mline 1: syntax error {}\x1b[0m", "x".repeat(2000));
    let runner = FakeRunner::new(vec![step_returning(RunOutput {
        exit_code: Some(2),
        stdout: Vec::new(),
        stderr: huge_stderr.into_bytes(),
        stdout_truncated: false,
        stderr_truncated: true,
        timed_out: false,
    })]);

    let err = build_with(dir.path(), "bad.sculta", false, &dummy_exe(), &runner).unwrap_err();
    assert_eq!(runner.calls().len(), 1);
    assert!(err.message.contains("line 1: syntax error"));
    assert!(!err.message.contains("\x1b[31m"));
    assert!(err.message.len() < 700, "error must stay clipped");
}

#[test]
fn input_size_empty_and_utf8_guards() {
    let dir = tempfile::tempdir().unwrap();
    let idle = FakeRunner::new(vec![]);

    // Missing file
    let err = build_with(dir.path(), "missing.sculta", false, &dummy_exe(), &idle).unwrap_err();
    assert!(err.message.contains("not found"));

    // Empty file
    fs::write(dir.path().join("empty.sculta"), "").unwrap();
    let err = build_with(dir.path(), "empty.sculta", false, &dummy_exe(), &idle).unwrap_err();
    assert!(err.message.contains("empty"));

    // Whitespace-only file
    fs::write(dir.path().join("blank.sculta"), "   \n\t\n").unwrap();
    let err = build_with(dir.path(), "blank.sculta", false, &dummy_exe(), &idle).unwrap_err();
    assert!(err.message.contains("empty"));

    // Binary / NUL file
    fs::write(dir.path().join("bin.sculta"), b"box(1,1,1)\0").unwrap();
    let err = build_with(dir.path(), "bin.sculta", false, &dummy_exe(), &idle).unwrap_err();
    assert!(err.message.contains("UTF-8"));

    // Oversized file (> 512 KiB)
    fs::write(
        dir.path().join("huge.sculta"),
        vec![b'a'; (MAX_INPUT_BYTES + 1) as usize],
    )
    .unwrap();
    let err = build_with(dir.path(), "huge.sculta", false, &dummy_exe(), &idle).unwrap_err();
    assert!(err.message.contains("512 KiB"));

    // Directory named like a scene file
    fs::create_dir(dir.path().join("folder.sculta")).unwrap();
    let err = build_with(dir.path(), "folder.sculta", false, &dummy_exe(), &idle).unwrap_err();
    assert!(err.message.contains("regular file"));
}

#[cfg(unix)]
#[test]
fn unix_symlink_and_hardlink_guards_on_input_and_outputs() {
    use std::os::unix::fs::symlink;

    let outside = tempfile::tempdir().unwrap();
    let secret = outside.path().join("outside.txt");
    fs::write(&secret, "OUTSIDE_CONTENT").unwrap();

    let dir = tempfile::tempdir().unwrap();
    let idle = FakeRunner::new(vec![]);

    // Symlink input rejected
    symlink(&secret, dir.path().join("link.sculta")).unwrap();
    let err = build_with(dir.path(), "link.sculta", false, &dummy_exe(), &idle).unwrap_err();
    assert!(err.message.contains("symbolic links"));

    // Hardlink input rejected
    fs::write(dir.path().join("real.sculta"), SMOKE_SCENE).unwrap();
    fs::hard_link(dir.path().join("real.sculta"), dir.path().join("hard.sculta")).unwrap();
    let err = build_with(dir.path(), "hard.sculta", false, &dummy_exe(), &idle).unwrap_err();
    assert!(err.message.contains("hard-linked"));

    // Clean standalone input for output link tests
    fs::write(dir.path().join("safe.sculta"), SMOKE_SCENE).unwrap();

    // Symlink output rejected EVEN WITH --replace, and outside target untouched!
    symlink(&secret, dir.path().join("safe.glb")).unwrap();
    let err = build_with(dir.path(), "safe.sculta", true, &dummy_exe(), &idle).unwrap_err();
    assert!(err.message.contains("symbolic links"));
    assert_eq!(fs::read_to_string(&secret).unwrap(), "OUTSIDE_CONTENT");
    fs::remove_file(dir.path().join("safe.glb")).unwrap();

    // Hardlink output rejected EVEN WITH --replace, and linked target untouched!
    let linked_target = dir.path().join("other.bin");
    fs::write(&linked_target, b"DO_NOT_TOUCH").unwrap();
    fs::hard_link(&linked_target, dir.path().join("safe.obj")).unwrap();
    let err = build_with(dir.path(), "safe.sculta", true, &dummy_exe(), &idle).unwrap_err();
    assert!(err.message.contains("hard-linked"));
    assert_eq!(fs::read(&linked_target).unwrap(), b"DO_NOT_TOUCH");
    fs::remove_file(dir.path().join("safe.obj")).unwrap();

    // Directory output rejected EVEN WITH --replace!
    fs::create_dir(dir.path().join("safe.png")).unwrap();
    let err = build_with(dir.path(), "safe.sculta", true, &dummy_exe(), &idle).unwrap_err();
    assert!(err.message.contains("regular file"));
}

#[test]
fn corrupt_artifacts_are_rejected_before_publish() {
    let cases: &[(&str, Option<Vec<u8>>, Option<Vec<u8>>, Option<Vec<u8>>, &str)] = &[
        (
            "missing glb",
            None,
            Some(synthetic_obj()),
            Some(synthetic_png(768, 768)),
            "did not produce a GLB",
        ),
        (
            "bad glb magic",
            Some(vec![0u8; 32]),
            Some(synthetic_obj()),
            Some(synthetic_png(768, 768)),
            "glTF magic",
        ),
        (
            "truncated glb length",
            Some({
                let mut g = synthetic_glb();
                g.pop();
                g
            }),
            Some(synthetic_obj()),
            Some(synthetic_png(768, 768)),
            "length does not match",
        ),
        (
            "empty obj geometry",
            Some(synthetic_glb()),
            Some(b"# comment only\n".to_vec()),
            Some(synthetic_png(768, 768)),
            "missing vertex or face",
        ),
        (
            "binary nul obj",
            Some(synthetic_glb()),
            Some(b"v 0 0 0\0\nf 1 1 1\n".to_vec()),
            Some(synthetic_png(768, 768)),
            "binary NUL",
        ),
        (
            "zero-size png",
            Some(synthetic_glb()),
            Some(synthetic_obj()),
            Some(synthetic_png(0, 768)),
            "zero image dimensions",
        ),
        (
            "truncated png missing IEND",
            Some(synthetic_glb()),
            Some(synthetic_obj()),
            Some({
                let mut p = synthetic_png(768, 768);
                p.truncate(33);
                p
            }),
            "missing IEND",
        ),
    ];

    for (label, glb, obj, png, expected) in cases {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("item.sculta"), SMOKE_SCENE).unwrap();
        let runner = FakeRunner::new(vec![
            step_returning(ok_json(clean_lint_json())),
            step_writing_outputs(
                glb.clone(),
                obj.clone(),
                png.clone(),
                ok_json(clean_eval_json()),
            ),
        ]);
        let err = build_with(dir.path(), "item.sculta", false, &dummy_exe(), &runner).unwrap_err();
        assert!(
            err.message.contains(expected),
            "case '{label}': got {:?}, expected substring {:?}",
            err.message,
            expected
        );
        assert!(!dir.path().join("item.glb").exists());
        assert!(!dir.path().join("item.obj").exists());
        assert!(!dir.path().join("item.png").exists());
    }
}

#[test]
fn timeout_and_truncated_stdout_fail_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("slow.sculta"), SMOKE_SCENE).unwrap();

    let timeout_runner = FakeRunner::new(vec![step_returning(RunOutput {
        exit_code: None,
        stdout: Vec::new(),
        stderr: Vec::new(),
        stdout_truncated: false,
        stderr_truncated: false,
        timed_out: true,
    })]);
    let err =
        build_with(dir.path(), "slow.sculta", false, &dummy_exe(), &timeout_runner).unwrap_err();
    assert!(err.message.contains("timed out"));

    let truncated_runner = FakeRunner::new(vec![step_returning(RunOutput {
        exit_code: Some(0),
        stdout: b"{\"clean\":true".to_vec(),
        stderr: Vec::new(),
        stdout_truncated: true,
        stderr_truncated: false,
        timed_out: false,
    })]);
    let err = build_with(
        dir.path(),
        "slow.sculta",
        false,
        &dummy_exe(),
        &truncated_runner,
    )
    .unwrap_err();
    assert!(err.message.contains("safety limit"));
}

#[test]
fn dimension_comparison_handles_float32_tolerance_and_catches_mismatch() {
    assert!(compare_dimensions([3.0, 2.0, 3.059999942], [3.0, 2.0, 3.06]).is_ok());
    assert!(compare_dimensions([100.0, 20.0, 5.0], [100.05, 20.0, 5.0]).is_ok());
    assert!(compare_dimensions([3.0, 2.0, 3.06], [3.0, 2.0, 3.10]).is_err());
    assert!(compare_dimensions([3.0, 2.0, 3.06], [3000.0, 2000.0, 3060.0]).is_err());
}

#[test]
fn spec_runs_trusted_subcommand_cleans_and_clips() {
    let runner = FakeRunner::new(vec![step_returning(RunOutput {
        exit_code: Some(0),
        stdout: b"\x1b[1mSculta Syntax\x1b[0m\nbox(w, d, h)\n".to_vec(),
        stderr: Vec::new(),
        stdout_truncated: false,
        stderr_truncated: false,
        timed_out: false,
    })]);

    let report = spec_with(&dummy_exe(), &runner).unwrap();
    assert!(report.ok);
    assert!(!report.truncated);
    assert_eq!(report.spec, "Sculta Syntax\nbox(w, d, h)");
    assert_eq!(format_spec_plain(&report), "Sculta Syntax\nbox(w, d, h)");

    let calls = runner.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].args, SPEC_ARGS);
}

#[test]
fn try_once_runs_smoke_scene_in_isolated_temp_dir() {
    let runner = happy_runner();
    let msg = try_once_with(&dummy_exe(), &runner).unwrap();
    assert!(msg.contains("3 parts"));
    assert!(msg.contains("260 triangles"));
    assert!(msg.contains("768x768"));

    let calls = runner.calls();
    assert_eq!(calls.len(), 4);
    // Temp dir was cleaned up on drop after try_once_with returned.
    assert!(!calls[0].cwd.exists());
}

#[test]
fn runner_rejects_relative_executable_path() {
    let dir = tempfile::tempdir().unwrap();
    let err = SystemProcessRunner
        .run(&RunRequest {
            executable: Path::new("sculta"),
            args: SPEC_ARGS,
            cwd: dir.path(),
            timeout: Duration::from_secs(2),
            max_stdout: 1024,
            max_stderr: 1024,
        })
        .unwrap_err();
    assert!(err.contains("absolute"));

    assert!(validated_executable(PathBuf::from("sculta")).is_err());
}

#[cfg(unix)]
#[test]
fn system_runner_clears_env_bounds_output_and_kills_on_timeout() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();

    // 1. Verify inherited env (e.g. HOME, USER) is cleared and stdout is bounded.
    let probe = dir.path().join("probe.sh");
    fs::write(
        &probe,
        "#!/bin/sh\nprintf 'H=%s;U=%s\\n' \"$HOME\" \"$USER\"\nprintf '0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ'\n",
    )
    .unwrap();
    fs::set_permissions(&probe, fs::Permissions::from_mode(0o700)).unwrap();

    let out = SystemProcessRunner
        .run(&RunRequest {
            executable: &probe,
            args: &[],
            cwd: dir.path(),
            timeout: Duration::from_secs(5),
            max_stdout: 16,
            max_stderr: 1024,
        })
        .unwrap();
    assert_eq!(out.exit_code, Some(0));
    assert!(!out.timed_out);
    assert!(out.stdout_truncated);
    assert_eq!(out.stdout.len(), 16);
    assert!(
        String::from_utf8_lossy(&out.stdout).starts_with("H=;U=\n"),
        "unexpected stdout: {:?}",
        String::from_utf8_lossy(&out.stdout)
    );

    // 2. Verify timeout kills and reaps the child promptly.
    let sleeper = dir.path().join("sleeper.sh");
    fs::write(&sleeper, "#!/bin/sh\nexec sleep 30\n").unwrap();
    fs::set_permissions(&sleeper, fs::Permissions::from_mode(0o700)).unwrap();

    let started = std::time::Instant::now();
    let out = SystemProcessRunner
        .run(&RunRequest {
            executable: &sleeper,
            args: &[],
            cwd: dir.path(),
            timeout: Duration::from_millis(120),
            max_stdout: 1024,
            max_stderr: 1024,
        })
        .unwrap();
    assert!(out.timed_out);
    assert_eq!(out.exit_code, None);
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[test]
fn cli_parses_sculta_build_and_spec_with_and_without_json() {
    use clap::Parser;

    for args in [
        &["eva", "sculta", "build", "tower.sculta"][..],
        &["eva", "sculta", "build", "tower.sculta", "--replace"][..],
        &["eva", "--json", "sculta", "build", "tower.sculta"][..],
        &["eva", "sculta", "build", "--json", "tower.sculta"][..],
        &["eva", "sculta", "spec"][..],
        &["eva", "--json", "sculta", "spec"][..],
    ] {
        let cli = crate::Cli::try_parse_from(args)
            .unwrap_or_else(|why| panic!("failed to parse {args:?}: {why}"));
        assert!(matches!(cli.command, crate::Command::Sculta { .. }));
    }

    // Reject arbitrary extra flags passed by a caller/agent.
    assert!(crate::Cli::try_parse_from(["eva", "sculta", "build", "tower.sculta", "--size", "1024"]).is_err());
    assert!(crate::Cli::try_parse_from(["eva", "sculta", "build", "tower.sculta", "--out", "x.glb"]).is_err());
}
