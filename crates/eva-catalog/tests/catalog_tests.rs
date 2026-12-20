use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use eva_catalog::{
    destination, discover, entries, entry, families, installed, library_rows, load_catalog,
    load_catalog_from_path, parse_catalog, parse_catalog_with_fs, Backend, CatalogEntry,
    CatalogError, CatalogFile, CatalogFs, CatalogMemoryModel, CatalogMeta, CatalogSettings,
    EngineArgsPolicy, Evidence, FileRole, InstalledStatus, KvPrecision, LibraryRow, MemoryExtra,
    RealFs, Status, ToolCalling, TrialEvidence, BACKENDS, BUILTIN_CATALOG_JSON,
};
use serde_json::{json, Value};

const REV: &str = "0123456789abcdef0123456789abcdef01234567";
const REV_OTHER: &str = "89abcdef0123456789abcdef0123456789abcdef";
const DSPARK: &str = "dspark-Inkling-2-Mini-Q8_0.gguf";

const ALLOWED_FLAGS: &[&str] = &[
    "--cache-type-k",
    "--cache-type-v",
    "--cache-ram",
    "--ctx-checkpoints",
    "--spec-type",
    "--spec-draft-n-max",
];

fn sha(ch: char) -> String {
    std::iter::repeat_n(ch, 64).collect()
}

fn allow_list(args: &[String]) -> bool {
    args.iter()
        .step_by(2)
        .all(|flag| ALLOWED_FLAGS.contains(&flag.as_str()))
}

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "eva-catalog-test-{label}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        let canonical = fs::canonicalize(&path).unwrap_or(path);
        Self { path: canonical }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn evidence_root(folder: &Path) -> PathBuf {
    let results = folder.join("results");
    fs::create_dir_all(&results).expect("create results dir");
    fs::write(results.join("alpha.json"), "{}").expect("write alpha.json");
    folder.to_path_buf()
}

fn by_id(list: Vec<CatalogEntry>) -> HashMap<String, CatalogEntry> {
    list.into_iter().map(|e| (e.id.clone(), e)).collect()
}

fn trial_value() -> Value {
    json!({
        "machine": "a test Mac",
        "peak_memory_gib": 3.5,
        "context": 32768,
        "tool_call": "passed"
    })
}

fn fixture() -> Value {
    json!({
        "schema": 1,
        "updated": "2026-11-22",
        "engine_build": "b12633",
        "families": {
            "plain": {
                "kv_kib_per_token": 64,
                "kv_fixed_gib": 0.0,
                "compute_gib": 1.0,
                "compute_gib_metal": 2.0,
                "token_overhead_bytes": 0
            },
            "packed": {"sizing": "tier"}
        },
        "models": [
            {
                "id": "alpha-q4",
                "label": "Alpha Q4",
                "family": "plain",
                "repo": "org/Alpha-GGUF",
                "revision": REV,
                "engine": "llama.cpp",
                "licence": "Apache-2.0",
                "files": [
                    {
                        "path": "Alpha-Q4-00001-of-00002.gguf",
                        "bytes": 1000,
                        "sha256": sha('a'),
                        "role": "weights"
                    },
                    {
                        "path": "Alpha-Q4-00002-of-00002.gguf",
                        "bytes": 400,
                        "sha256": sha('b'),
                        "role": "weights",
                        "resident": false
                    },
                    {
                        "path": "chat_template.jinja",
                        "bytes": 50,
                        "sha256": null,
                        "role": "companion"
                    },
                    {
                        "path": "adapters/Alpha-pi-lora-F16.gguf",
                        "bytes": 30,
                        "sha256": sha('c'),
                        "role": "lora",
                        "repo": "hub/Alpha-adapted",
                        "revision": REV_OTHER
                    },
                    {
                        "path": "mmproj-Alpha.gguf",
                        "bytes": 70,
                        "sha256": sha('d'),
                        "role": "vision"
                    }
                ]
            },
            {
                "id": "beta-sq",
                "label": "Beta SQ",
                "family": "packed",
                "repo": "org/Beta-Strata",
                "revision": REV,
                "engine": "Strata",
                "licence": "MIT",
                "licence_note": "Read the Beta terms before you use it.",
                "files": [
                    {
                        "path": "Beta.strata",
                        "bytes": 2000,
                        "sha256": sha('e'),
                        "role": "weights"
                    }
                ]
            }
        ],
        "picks": [
            {
                "id": "alpha-q8",
                "model": "alpha-q4",
                "backends": ["cuda", "vulkan", "metal", "cpu"],
                "min_memory_gib": 0,
                "rank": 1,
                "status": "measured",
                "evidence": "results/alpha.json",
                "measured_on": "a test card",
                "tool_calling": "ok",
                "why": "A fixture pick.",
                "settings": {
                    "context": 32768,
                    "engine_args": ["--cache-type-k", "q8_0", "--cache-type-v", "q8_0"]
                }
            },
            {
                "id": "alpha-mmap",
                "model": "alpha-q4",
                "backends": ["cuda", "vulkan", "metal", "cpu"],
                "min_memory_gib": 0,
                "rank": 2,
                "status": "suggested",
                "tool_calling": "ok",
                "why": "A fixture pick.",
                "needs_engine_args": true,
                "settings": {
                    "context": 32768,
                    "engine_args": ["--load-mode", "mmap"]
                }
            },
            {
                "id": "alpha-lazy",
                "model": "alpha-q4",
                "backends": ["cuda", "vulkan", "metal", "cpu"],
                "min_memory_gib": 0,
                "rank": 3,
                "status": "suggested",
                "tool_calling": "ok",
                "why": "A fixture pick.",
                "settings": {
                    "context": 32768,
                    "engine_args": [
                        "--cache-type-k", "q8_0",
                        "--cache-type-v", "q8_0",
                        "--lazy-mode", "on"
                    ]
                }
            },
            {
                "id": "alpha-pi",
                "model": "alpha-q4",
                "backends": ["cuda", "vulkan", "metal", "cpu"],
                "min_memory_gib": 0,
                "rank": 4,
                "status": "suggested",
                "tool_calling": "ok",
                "why": "A fixture pick.",
                "settings": {
                    "context": 131072,
                    "lora": true,
                    "thinking": "off"
                },
                "extras": [{"label": "Draft head", "gib": 0.5}]
            },
            {
                "id": "alpha-peak",
                "model": "alpha-q4",
                "backends": ["cuda", "vulkan", "metal", "cpu"],
                "min_memory_gib": 0,
                "rank": 5,
                "status": "suggested",
                "tool_calling": "ok",
                "why": "A fixture pick.",
                "need_gib": 3.5,
                "settings": {"context": 32768}
            },
            {
                "id": "beta-fp8",
                "model": "beta-sq",
                "backends": ["cuda"],
                "min_memory_gib": 16,
                "rank": 1,
                "status": "suggested",
                "tool_calling": "ok",
                "why": "A fixture pick.",
                "settings": {"context": 16384, "kv": "fp8"}
            }
        ]
    })
}

// ============================================================================
// LibraryTest (translated from tests/test_catalog.py)
// ============================================================================

#[test]
fn test_families_token_match() {
    let listed = [
        "Exploration-7B.gguf",
        "mistral-7b-qlora-merged.Q4_K_M.gguf",
        "x-lorablated.gguf",
    ];
    let hidden = [
        "Qwen3.8-27B-pi-lora-F16.gguf",
        "pi-lora.gguf",
        "mmproj-f16.gguf",
        "m.mmproj-f16.gguf",
        "adapter_model.gguf",
        "Projector-Q8.gguf",
        "Inkling-2-Mini-Vision.strata",
    ];
    let rows = families(listed.iter().chain(hidden.iter()).map(|&n| (n, 7u64)));
    let names: Vec<&str> = rows.iter().map(|r| r.path.as_str()).collect();
    assert_eq!(names, listed);
}

#[test]
fn test_families_groups_shards_and_skips_partial_sets() {
    let rows = families([
        ("dir/Model-00001-of-00002.gguf", 100),
        ("dir/Model-00002-of-00002.gguf", 250),
        ("dir/Incomplete-00001-of-00003.gguf", 100),
        ("dir/Incomplete-00002-of-00003.gguf", 100),
        ("dir/Orphan-00002-of-00002.gguf", 100),
        ("dir/Single.gguf_file", 42),
        ("dir/Pack.strata", 99),
        ("dir/README.md", 10),
    ]);
    assert_eq!(
        rows,
        vec![
            LibraryRow {
                path: "dir/Model-00001-of-00002.gguf".into(),
                files: vec![
                    "dir/Model-00001-of-00002.gguf".into(),
                    "dir/Model-00002-of-00002.gguf".into(),
                ],
                bytes: 350,
            },
            LibraryRow {
                path: "dir/Pack.strata".into(),
                files: vec!["dir/Pack.strata".into()],
                bytes: 99,
            },
            LibraryRow {
                path: "dir/Single.gguf_file".into(),
                files: vec!["dir/Single.gguf_file".into()],
                bytes: 42,
            },
        ]
    );
}

#[test]
fn test_discover_prunes_cache_git_node_modules() {
    let tmp = TempDir::new("discover-prune");
    for folder in [".cache", ".git", "node_modules", "sub"] {
        let deep = tmp.path().join(folder).join("deep");
        fs::create_dir_all(&deep).unwrap();
        fs::write(deep.join("model.gguf"), b"12345").unwrap();
    }
    fs::write(tmp.path().join("notes.txt"), "not a model").unwrap();
    let kept = tmp
        .path()
        .join("sub")
        .join("deep")
        .join("model.gguf")
        .to_string_lossy()
        .into_owned();
    let expected = vec![LibraryRow {
        path: kept.clone(),
        files: vec![kept],
        bytes: 5,
    }];
    assert_eq!(discover(tmp.path()), expected);
    assert_eq!(library_rows(tmp.path()), expected);
    assert!(library_rows(tmp.path().join("does-not-exist")).is_empty());
}

// ============================================================================
// CatalogTest (translated from tests/test_catalog.py)
// ============================================================================

#[test]
fn test_shipped_catalog_is_valid() {
    let raw: Value = serde_json::from_str(BUILTIN_CATALOG_JSON).unwrap();
    let raw_picks = raw["picks"].as_array().unwrap();

    // Create a scratch evidence root containing all referenced result files so measured picks stay measured.
    let tmp = TempDir::new("shipped-valid");
    for pick in raw_picks {
        if let Some(ev) = pick.get("evidence").and_then(Value::as_str) {
            let p = tmp.path().join(ev);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(&p, "{}").unwrap();
        }
    }

    let catalog = load_catalog(Some(tmp.path()), EngineArgsPolicy::AcceptAll).unwrap();
    assert_eq!(catalog.meta.schema, 1);
    assert_eq!(catalog.entries.len(), raw_picks.len());
    assert_eq!(catalog.entries.len(), 29);

    let loaded = by_id(catalog.entries.clone());
    assert_eq!(loaded.len(), catalog.entries.len());

    for row in raw_picks {
        if row["status"].as_str() == Some("measured") {
            let id = row["id"].as_str().unwrap();
            assert_eq!(loaded[id].status, Status::Measured, "pick {id}");
        }
    }

    for backend in BACKENDS {
        assert!(
            catalog
                .entries
                .iter()
                .any(|e| e.backends.contains(&backend) && e.min_memory_gib == 0.0),
            "missing 0-GiB fallback pick for {backend:?}"
        );
    }

    let plain = load_catalog(None, EngineArgsPolicy::RejectAll).unwrap();
    assert!(!plain.entries.is_empty());
    assert!(plain
        .entries
        .iter()
        .all(|e| e.settings.engine_args.is_none()));
}

#[test]
fn test_inkling_gguf_models_list_the_dspark_drafter() {
    let raw: Value = serde_json::from_str(BUILTIN_CATALOG_JSON).unwrap();
    let expected_drafter = json!({
        "path": DSPARK,
        "bytes": 503889952,
        "sha256": "3da00cf7c31bbe5662b3c0d373ecf782d74d32ef43990acc158ce60c2add72e0",
        "role": "draft",
        "repo": "unsloth/Inkling-2-Mini-GGUF",
        "revision": "8078d149286eec7193795413b9e0643da6d11fa1"
    });

    let mut listing = Vec::new();
    for model in raw["models"].as_array().unwrap() {
        let files = model["files"].as_array().unwrap();
        let drafts: Vec<&Value> = files
            .iter()
            .filter(|f| f["role"].as_str() == Some("draft"))
            .collect();
        if model["family"].as_str() == Some("inkling-2-mini") {
            listing.push(model["id"].as_str().unwrap().to_string());
            assert_eq!(drafts, vec![&expected_drafter]);
            assert_eq!(files[0]["role"].as_str(), Some("weights"));
        } else {
            assert!(drafts.is_empty());
        }
    }
    assert_eq!(listing.len(), 3);

    let catalog = load_catalog(None, EngineArgsPolicy::AcceptAll).unwrap();
    for item in &catalog.entries {
        assert!(
            item.files.iter().all(|f| f.role != FileRole::Draft),
            "pick {} should not include draft in files",
            item.id
        );
        if !listing.contains(&item.model) {
            assert!(item.drafter.is_empty());
            continue;
        }
        assert!(!item.settings.draft);
        assert_eq!(
            item.drafter,
            vec![CatalogFile {
                repo: "unsloth/Inkling-2-Mini-GGUF".into(),
                revision: "8078d149286eec7193795413b9e0643da6d11fa1".into(),
                path: DSPARK.into(),
                name: DSPARK.into(),
                bytes: 503889952,
                sha256: Some(
                    "3da00cf7c31bbe5662b3c0d373ecf782d74d32ef43990acc158ce60c2add72e0".into()
                ),
                role: FileRole::Draft,
            }]
        );
    }
}

#[test]
fn test_draft_files_follow_the_draft_setting() {
    let tmp = TempDir::new("draft-setting");
    let root = evidence_root(tmp.path());
    let mut data = fixture();
    data["models"][0]["files"].as_array_mut().unwrap().push(json!({
        "path": "Alpha-draft.gguf",
        "bytes": 5,
        "sha256": "ab".repeat(32),
        "role": "draft"
    }));
    data["picks"][4]["settings"]["draft"] = json!(true);

    let joined = by_id(
        parse_catalog(&data, Some(&root), EngineArgsPolicy::AcceptAll)
            .unwrap()
            .entries,
    );
    let drafted = &joined["alpha-peak"];
    let plain = &joined["alpha-q8"];
    assert_eq!(drafted.files.last().unwrap().name, "Alpha-draft.gguf");
    assert_eq!(drafted.download_bytes, 1455);
    assert!(plain.files.iter().all(|f| f.role != FileRole::Draft));
    assert_eq!(plain.drafter[0].name, "Alpha-draft.gguf");
    assert!(joined["beta-fp8"].drafter.is_empty());

    data["models"][0]["files"]
        .as_array_mut()
        .unwrap()
        .last_mut()
        .unwrap()["sha256"] = Value::Null;
    let err = parse_catalog(&data, Some(&root), EngineArgsPolicy::AcceptAll).unwrap_err();
    assert!(matches!(err, CatalogError::Damaged { .. }));
    assert!(err.to_string().contains("alpha-q4"));
    assert!(err.to_string().contains("sha256"));
}

#[test]
fn removing_a_download_preserves_shared_weights_and_unrelated_files() {
    let tmp = TempDir::new("remove-variant");
    let mut catalog = eva_catalog::load_catalog(None, EngineArgsPolicy::AcceptAll).unwrap();
    let mut base = catalog.entries[0].clone();
    base.id = "base".into();
    base.files.truncate(1);
    base.files[0].name = "weights.gguf".into();
    base.files[0].bytes = 3;
    let mut tuned = base.clone();
    tuned.id = "adapted".into();
    tuned.settings.lora = true;
    let mut adapter = base.files[0].clone();
    adapter.name = "extras/adapter.gguf".into();
    adapter.role = eva_catalog::FileRole::Lora;
    tuned.files.push(adapter);
    catalog.entries = vec![base.clone(), tuned.clone()];
    let dir = eva_catalog::destination(&base, tmp.path()).unwrap();
    fs::create_dir_all(dir.join("extras")).unwrap();
    let adapter = dir.join("extras/adapter.gguf");
    let weights = dir.join("weights.gguf");
    fs::write(&weights, "abc").unwrap();
    fs::write(&adapter, "def").unwrap();
    fs::write(dir.join("notes"), "keep").unwrap();
    let args = eva_catalog::llama_args(&tuned, tmp.path()).unwrap();
    assert!(args.windows(2).any(|a| a[0] == "--lora" && Path::new(&a[1]) == adapter));
    let remove = |model: &eva_catalog::CatalogEntry, running: Option<&str>| {
        eva_catalog::remove_download(&catalog, model, tmp.path(), running)
    };
    assert!(remove(&base, None).is_err());
    assert!(remove(&tuned, Some("base")).is_err());
    assert!(adapter.exists());
    remove(&tuned, None).unwrap();
    assert!(!adapter.exists());
    assert!(weights.exists());
    fs::write(&weights, "changed size").unwrap();
    assert!(remove(&base, None).is_err());
    assert!(weights.exists());
    fs::write(&weights, "abc").unwrap();
    remove(&base, None).unwrap();
    assert!(!weights.exists());
    assert_eq!(fs::read_to_string(dir.join("notes")).unwrap(), "keep");
}

#[test]
fn test_parse_catalog_rejects_bad_values() {
    let tmp = TempDir::new("reject-bad");
    let root = evidence_root(tmp.path());
    assert_eq!(
        parse_catalog(&fixture(), Some(&root), EngineArgsPolicy::AcceptAll)
            .unwrap()
            .entries
            .len(),
        6
    );

    let mutations: Vec<(&str, &str, Box<dyn Fn(&mut Value)>)> = vec![
        ("schema 2", "schema", Box::new(|d| d["schema"] = json!(2))),
        (
            "schema true",
            "schema",
            Box::new(|d| d["schema"] = json!(true)),
        ),
        (
            "models not a list",
            "models",
            Box::new(|d| d["models"] = json!({})),
        ),
        (
            "branch revision",
            "revision",
            Box::new(|d| d["models"][0]["revision"] = json!("main")),
        ),
        (
            "escaping path",
            "path",
            Box::new(|d| d["models"][0]["files"][0]["path"] = json!("../x.gguf")),
        ),
        (
            "dotted path",
            "path",
            Box::new(|d| d["models"][0]["files"][0]["path"] = json!("a/..b/x.gguf")),
        ),
        (
            "weights without sha256",
            "sha256",
            Box::new(|d| d["models"][0]["files"][0]["sha256"] = Value::Null),
        ),
        (
            "zero bytes",
            "bytes",
            Box::new(|d| d["models"][0]["files"][0]["bytes"] = json!(0)),
        ),
        (
            "file repo without revision",
            "repo",
            Box::new(|d| d["models"][0]["files"][0]["repo"] = json!("org/Other")),
        ),
        (
            "duplicate file name",
            "duplicate",
            Box::new(|d| {
                let dup = d["models"][0]["files"][2].clone();
                d["models"][0]["files"].as_array_mut().unwrap().push(dup);
            }),
        ),
        (
            "no weights",
            "weights",
            Box::new(|d| d["models"][1]["files"][0]["role"] = json!("companion")),
        ),
        (
            "unknown family",
            "family",
            Box::new(|d| d["models"][0]["family"] = json!("missing")),
        ),
        (
            "family not text",
            "family",
            Box::new(|d| d["models"][0]["family"] = json!(["plain"])),
        ),
        (
            "family number missing",
            "compute_gib",
            Box::new(|d| {
                d["families"]["plain"]
                    .as_object_mut()
                    .unwrap()
                    .remove("compute_gib");
            }),
        ),
        (
            "unknown engine",
            "engine",
            Box::new(|d| d["models"][0]["engine"] = json!("Auto")),
        ),
        (
            "blank label",
            "label",
            Box::new(|d| d["models"][0]["label"] = json!("  ")),
        ),
        (
            "status tested",
            "status",
            Box::new(|d| d["picks"][0]["status"] = json!("tested")),
        ),
        (
            "measured without evidence",
            "evidence",
            Box::new(|d| {
                d["picks"][0].as_object_mut().unwrap().remove("evidence");
            }),
        ),
        (
            "measured without measured_on",
            "measured_on",
            Box::new(|d| {
                d["picks"][0].as_object_mut().unwrap().remove("measured_on");
            }),
        ),
        (
            "evidence outside results",
            "evidence",
            Box::new(|d| d["picks"][0]["evidence"] = json!("results/../secret.json")),
        ),
        (
            "context true",
            "context",
            Box::new(|d| d["picks"][0]["settings"]["context"] = json!(true)),
        ),
        (
            "context too small",
            "context",
            Box::new(|d| d["picks"][0]["settings"]["context"] = json!(512)),
        ),
        (
            "kv q8_0",
            "kv",
            Box::new(|d| d["picks"][0]["settings"]["kv"] = json!("q8_0")),
        ),
        (
            "lora not a bool",
            "lora",
            Box::new(|d| d["picks"][0]["settings"]["lora"] = json!(1)),
        ),
        (
            "odd engine_args",
            "engine_args",
            Box::new(|d| {
                d["picks"][0]["settings"]["engine_args"] =
                    json!(["--cache-type-k", "q8_0", "--cache-type-v", "q8_0", "--cache-ram"])
            }),
        ),
        (
            "engine_args value with space",
            "engine_args",
            Box::new(|d| {
                d["picks"][0]["settings"]["engine_args"] = json!(["--spec-type", "draft mtp"])
            }),
        ),
        (
            "engine_args value with semicolon",
            "engine_args",
            Box::new(|d| {
                d["picks"][0]["settings"]["engine_args"] = json!(["--spec-type", "a;b"])
            }),
        ),
        (
            "engine_args repeated flag",
            "engine_args",
            Box::new(|d| {
                d["picks"][0]["settings"]["engine_args"] =
                    json!(["--cache-ram", "1", "--cache-ram", "2"])
            }),
        ),
        (
            "engine_args bad flag",
            "engine_args",
            Box::new(|d| d["picks"][0]["settings"]["engine_args"] = json!(["-c", "1"])),
        ),
        (
            "cache type k without v",
            "cache types",
            Box::new(|d| {
                d["picks"][0]["settings"]["engine_args"] = json!(["--cache-type-k", "q8_0"])
            }),
        ),
        (
            "cache types differ",
            "cache types",
            Box::new(|d| {
                d["picks"][0]["settings"]["engine_args"] =
                    json!(["--cache-type-k", "q8_0", "--cache-type-v", "f16"])
            }),
        ),
        (
            "unknown cache type",
            "cache types",
            Box::new(|d| {
                d["picks"][0]["settings"]["engine_args"] =
                    json!(["--cache-type-k", "q5_1", "--cache-type-v", "q5_1"])
            }),
        ),
        (
            "settings model",
            "settings",
            Box::new(|d| d["picks"][0]["settings"]["model"] = json!("/tmp/x.gguf")),
        ),
        (
            "settings engine",
            "settings",
            Box::new(|d| d["picks"][0]["settings"]["engine"] = json!("Auto")),
        ),
        (
            "Strata on vulkan",
            "Strata",
            Box::new(|d| d["picks"][5]["backends"] = json!(["cuda", "vulkan"])),
        ),
        (
            "Strata with engine_args",
            "engine_args",
            Box::new(|d| {
                d["picks"][5]["settings"]["engine_args"] =
                    json!(["--cache-type-k", "q8_0", "--cache-type-v", "q8_0"])
            }),
        ),
        (
            "duplicate pick id",
            "pick id",
            Box::new(|d| d["picks"][1]["id"] = json!("alpha-q8")),
        ),
        (
            "pick model unknown",
            "model",
            Box::new(|d| d["picks"][0]["model"] = json!("gamma")),
        ),
        (
            "pick model not text",
            "model",
            Box::new(|d| d["picks"][0]["model"] = json!(["alpha-q4"])),
        ),
        (
            "unknown backend",
            "backends",
            Box::new(|d| d["picks"][0]["backends"] = json!(["cuda", "rocm"])),
        ),
        (
            "repeated backend",
            "backends",
            Box::new(|d| d["picks"][0]["backends"] = json!(["cuda", "cuda"])),
        ),
        (
            "tier negative",
            "min_memory_gib",
            Box::new(|d| d["picks"][0]["min_memory_gib"] = json!(-1)),
        ),
        (
            "rank zero",
            "rank",
            Box::new(|d| d["picks"][0]["rank"] = json!(0)),
        ),
        (
            "tool_calling",
            "tool_calling",
            Box::new(|d| d["picks"][0]["tool_calling"] = json!("great")),
        ),
        (
            "why too long",
            "why",
            Box::new(|d| d["picks"][0]["why"] = json!("x".repeat(241))),
        ),
        (
            "extras",
            "extras",
            Box::new(|d| d["picks"][0]["extras"] = json!([{"label": "Head", "gib": -1}])),
        ),
        (
            "need_gib",
            "need_gib",
            Box::new(|d| d["picks"][0]["need_gib"] = json!(0)),
        ),
        (
            "needs_engine_args",
            "needs_engine_args",
            Box::new(|d| d["picks"][0]["needs_engine_args"] = json!("yes")),
        ),
    ];

    for (name, expected_word, mutate) in &mutations {
        let mut data = fixture();
        mutate(&mut data);
        let err = parse_catalog(&data, Some(&root), EngineArgsPolicy::AcceptAll)
            .expect_err(&format!("expected failure for mutation '{name}'"));
        assert!(matches!(err, CatalogError::Damaged { .. }), "{name}: {err}");
        assert!(
            err.to_string().contains(expected_word),
            "mutation '{name}' error '{err}' should mention '{expected_word}'"
        );
    }

    for bad_root in [Value::Null, json!([]), json!({"schema": 1})] {
        let err = parse_catalog(&bad_root, Some(&root), EngineArgsPolicy::RejectAll).unwrap_err();
        assert!(matches!(err, CatalogError::Damaged { .. }));
    }

    // Non-JSON / non-finite / overflow numbers rejected when loading from file
    for bad_num in ["Infinity", "NaN", "1e400"] {
        let raw = format!(
            r#"{{"schema":1,"families":{{"plain":{{"kv_kib_per_token":64,"kv_fixed_gib":0,"compute_gib":{bad_num},"compute_gib_metal":2,"token_overhead_bytes":0}}}},"models":[],"picks":[]}}"#
        );
        let file = tmp.path().join(format!("bad-{bad_num}.json"));
        fs::write(&file, raw).unwrap();
        let err = load_catalog_from_path(&file, Some(&root), EngineArgsPolicy::AcceptAll)
            .unwrap_err();
        assert!(matches!(err, CatalogError::Damaged { .. }), "{bad_num}");
    }
}

#[test]
fn test_parse_catalog_engine_args() {
    let tmp = TempDir::new("engine-args");
    let root = evidence_root(tmp.path());
    let data = fixture();

    let plain = by_id(
        parse_catalog(&data, Some(&root), EngineArgsPolicy::RejectAll)
            .unwrap()
            .entries,
    );
    assert!(plain["alpha-q8"].settings.engine_args.is_none());
    assert_eq!(plain["alpha-q8"].kv, KvPrecision::F16);
    assert!(!plain.contains_key("alpha-mmap"));
    assert_eq!(plain["alpha-pi"].kv, KvPrecision::Q8_0);
    assert_eq!(plain["alpha-peak"].kv, KvPrecision::F16);
    assert_eq!(plain["beta-fp8"].kv, KvPrecision::Fp8);

    let limited = by_id(
        parse_catalog(&data, Some(&root), EngineArgsPolicy::Custom(&allow_list))
            .unwrap()
            .entries,
    );
    assert_eq!(
        limited["alpha-q8"].settings.engine_args,
        Some(vec![
            "--cache-type-k".into(),
            "q8_0".into(),
            "--cache-type-v".into(),
            "q8_0".into(),
        ])
    );
    assert_eq!(limited["alpha-q8"].kv, KvPrecision::Q8_0);
    assert!(!limited.contains_key("alpha-mmap"));
    assert!(limited["alpha-lazy"].settings.engine_args.is_none());
    assert_eq!(limited["alpha-lazy"].kv, KvPrecision::F16);

    let every = by_id(
        parse_catalog(&data, Some(&root), EngineArgsPolicy::AcceptAll)
            .unwrap()
            .entries,
    );
    assert!(every.contains_key("alpha-mmap"));
    assert_eq!(every["alpha-lazy"].kv, KvPrecision::Q8_0);
    assert_eq!(
        every["alpha-lazy"].settings.engine_args,
        Some(vec![
            "--cache-type-k".into(),
            "q8_0".into(),
            "--cache-type-v".into(),
            "q8_0".into(),
            "--lazy-mode".into(),
            "on".into(),
        ])
    );

    let mut auto_strata = fixture();
    auto_strata["picks"][5]["settings"]["kv"] = json!("auto");
    let auto_map = by_id(
        parse_catalog(&auto_strata, Some(&root), EngineArgsPolicy::AcceptAll)
            .unwrap()
            .entries,
    );
    assert_eq!(auto_map["beta-fp8"].kv, KvPrecision::F16);

    // Bad engine_args syntax is refused even when policy is RejectAll
    let mut bad_args = fixture();
    bad_args["picks"][1]["settings"]["engine_args"] = json!(["--load-mode", "bad value"]);
    assert!(parse_catalog(&bad_args, Some(&root), EngineArgsPolicy::RejectAll).is_err());
}

#[test]
fn test_parse_catalog_downgrades_measured_without_evidence() {
    let tmp = TempDir::new("downgrade");
    let root = evidence_root(tmp.path());
    let empty = tmp.path().join("empty");

    let kept = by_id(
        parse_catalog(&fixture(), Some(&root), EngineArgsPolicy::AcceptAll)
            .unwrap()
            .entries,
    );
    assert_eq!(kept["alpha-q8"].status, Status::Measured);
    assert_eq!(
        kept["alpha-q8"].evidence,
        Some(Evidence::Path("results/alpha.json".into()))
    );
    assert_eq!(kept["alpha-q8"].measured_on.as_deref(), Some("a test card"));
    assert!(kept["alpha-pi"].evidence.is_none());

    let lowered = by_id(
        parse_catalog(&fixture(), Some(&empty), EngineArgsPolicy::AcceptAll)
            .unwrap()
            .entries,
    );
    assert_eq!(lowered["alpha-q8"].status, Status::Suggested);
    assert!(lowered["alpha-q8"].evidence.is_none());
    assert!(lowered["alpha-q8"].measured_on.is_none());
}

#[test]
fn test_suggested_pick_keeps_its_evidence_object() {
    let tmp = TempDir::new("trial-evidence");
    let root = evidence_root(tmp.path());
    let empty = tmp.path().join("empty");

    let mut data = fixture();
    data["picks"][4]["evidence"] = json!({
        "machine": " a test Mac ",
        "peak_memory_gib": 3.5,
        "context": 32768,
        "tool_call": "passed",
        "file": "results/alpha.json",
        "power": "battery",
        "tokens_per_second": 41.5
    });
    data["picks"][3]["evidence"] = json!("results/alpha.json");

    for (ev_root, expect_file) in [(&root, Some("results/alpha.json".to_string())), (&empty, None)]
    {
        let loaded = by_id(
            parse_catalog(&data, Some(ev_root), EngineArgsPolicy::AcceptAll)
                .unwrap()
                .entries,
        );
        let tried = &loaded["alpha-peak"];
        assert_eq!(
            tried.evidence,
            Some(Evidence::Trial(TrialEvidence {
                machine: Some("a test Mac".into()),
                peak_memory_gib: Some(3.5),
                context: Some(32768),
                tool_call: Some("passed".into()),
                file: expect_file,
            }))
        );
        assert_eq!(tried.status, Status::Suggested);
        assert!(tried.measured_on.is_none());
        assert_eq!(
            tried.memory_model,
            CatalogMemoryModel::Measured { need_gib: 3.5 }
        );
        assert!(loaded["alpha-pi"].evidence.is_none());
    }

    let mutations: Vec<(&str, Box<dyn Fn(&mut Value)>)> = vec![
        (
            "machine missing",
            Box::new(|t| {
                t.as_object_mut().unwrap().remove("machine");
            }),
        ),
        ("machine blank", Box::new(|t| t["machine"] = json!("  "))),
        (
            "machine too long",
            Box::new(|t| t["machine"] = json!("x".repeat(61))),
        ),
        ("machine not text", Box::new(|t| t["machine"] = json!(48))),
        ("peak zero", Box::new(|t| t["peak_memory_gib"] = json!(0))),
        (
            "peak true",
            Box::new(|t| t["peak_memory_gib"] = json!(true)),
        ),
        (
            "peak text",
            Box::new(|t| t["peak_memory_gib"] = json!("3.5")),
        ),
        (
            "context missing",
            Box::new(|t| {
                t.as_object_mut().unwrap().remove("context");
            }),
        ),
        ("context too small", Box::new(|t| t["context"] = json!(512))),
        (
            "context not whole",
            Box::new(|t| t["context"] = json!(32768.0)),
        ),
        (
            "tool_call unknown",
            Box::new(|t| t["tool_call"] = json!("maybe")),
        ),
        (
            "tool_call missing",
            Box::new(|t| {
                t.as_object_mut().unwrap().remove("tool_call");
            }),
        ),
        (
            "file outside results",
            Box::new(|t| t["file"] = json!("secret.json")),
        ),
        (
            "file escaping",
            Box::new(|t| t["file"] = json!("results/../secret.json")),
        ),
        (
            "file not text",
            Box::new(|t| t["file"] = json!(["results/alpha.json"])),
        ),
        ("file null", Box::new(|t| t["file"] = Value::Null)),
    ];

    for (name, mutate) in &mutations {
        let mut d = fixture();
        d["picks"][4]["evidence"] = trial_value();
        mutate(&mut d["picks"][4]["evidence"]);
        let err = parse_catalog(&d, Some(&root), EngineArgsPolicy::AcceptAll)
            .expect_err(&format!("expected failure for trial mutation '{name}'"));
        assert!(
            err.to_string().contains("pick alpha-peak evidence"),
            "{name}: {err}"
        );
    }

    for odd in [
        json!([trial_value()]),
        json!([]),
        json!({}),
        json!(3.5),
        json!(true),
        Value::Null,
    ] {
        let mut d = fixture();
        d["picks"][4]["evidence"] = odd;
        let err = parse_catalog(&d, Some(&root), EngineArgsPolicy::AcceptAll).unwrap_err();
        assert!(err.to_string().contains("pick alpha-peak evidence"));
    }

    // Measured pick cannot have a trial object as evidence
    let mut d = fixture();
    d["picks"][0]["evidence"] = trial_value();
    assert!(parse_catalog(&d, Some(&root), EngineArgsPolicy::AcceptAll).is_err());
}

struct DeniedFs {
    calls: AtomicUsize,
}

impl CatalogFs for DeniedFs {
    fn is_file(&self, _path: &Path) -> io::Result<bool> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Permission denied",
        ))
    }
    fn is_dir(&self, path: &Path) -> bool {
        RealFs.is_dir(path)
    }
    fn file_size(&self, path: &Path) -> io::Result<u64> {
        RealFs.file_size(path)
    }
    fn read_to_string(&self, path: &Path) -> io::Result<String> {
        RealFs.read_to_string(path)
    }
    fn walk_files(&self, root: &Path, skip_dirs: &[&str]) -> Vec<(String, u64)> {
        RealFs.walk_files(root, skip_dirs)
    }
}

#[test]
fn test_unreadable_results_folder_counts_as_missing() {
    let tmp = TempDir::new("unreadable-results");
    let root = evidence_root(tmp.path());
    let mut data = fixture();
    data["picks"][4]["evidence"] = json!({
        "machine": "a test Mac",
        "peak_memory_gib": 3.5,
        "context": 32768,
        "tool_call": "passed",
        "file": "results/alpha.json"
    });

    let fs = DeniedFs {
        calls: AtomicUsize::new(0),
    };
    let loaded = by_id(
        parse_catalog_with_fs(&data, Some(&root), EngineArgsPolicy::AcceptAll, &fs)
            .unwrap()
            .entries,
    );
    assert_eq!(fs.calls.load(Ordering::Relaxed), 2);
    assert_eq!(loaded["alpha-q8"].status, Status::Suggested);
    assert!(loaded["alpha-q8"].evidence.is_none());
    assert!(loaded["alpha-q8"].measured_on.is_none());
    assert_eq!(
        loaded["alpha-peak"].evidence,
        Some(Evidence::Trial(TrialEvidence {
            machine: Some("a test Mac".into()),
            peak_memory_gib: Some(3.5),
            context: Some(32768),
            tool_call: Some("passed".into()),
            file: None,
        }))
    );
}

#[test]
fn test_shipped_catalog_carries_apple_evidence_and_integrates_with_eva_recommend() {
    let raw: Value = serde_json::from_str(BUILTIN_CATALOG_JSON).unwrap();
    let tmp_with = TempDir::new("apple-with");
    let tmp_empty = TempDir::new("apple-empty");

    for pick in raw["picks"].as_array().unwrap() {
        if let Some(file) = pick
            .get("evidence")
            .and_then(|e| e.get("file"))
            .and_then(Value::as_str)
        {
            let p = tmp_with.path().join(file);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(&p, "{}").unwrap();
        }
    }

    for root in [tmp_with.path(), tmp_empty.path()] {
        let loaded = by_id(
            parse_catalog(&raw, Some(root), EngineArgsPolicy::AcceptAll)
                .unwrap()
                .entries,
        );
        let mut tried = 0;
        for row in raw["picks"].as_array().unwrap() {
            if let Some(ev) = row.get("evidence").and_then(Value::as_object) {
                tried += 1;
                let id = row["id"].as_str().unwrap();
                let item = &loaded[id];
                let expected_file = ev
                    .get("file")
                    .and_then(Value::as_str)
                    .filter(|f| root.join(f).is_file())
                    .map(String::from);
                let expected_trial = TrialEvidence {
                    machine: Some(ev["machine"].as_str().unwrap().to_string()),
                    peak_memory_gib: Some(ev["peak_memory_gib"].as_f64().unwrap()),
                    context: Some(ev["context"].as_u64().unwrap()),
                    tool_call: Some(ev["tool_call"].as_str().unwrap().to_string()),
                    file: expected_file,
                };
                assert_eq!(item.evidence, Some(Evidence::Trial(expected_trial)), "{id}");
                assert_eq!(
                    item.memory_model,
                    CatalogMemoryModel::Measured {
                        need_gib: ev["peak_memory_gib"].as_f64().unwrap()
                    },
                    "{id}"
                );
            }
        }
        assert_eq!(tried, 6);
    }

    // Verify end-to-end integration with eva_recommend::recommend using to_recommend_entry()
    let catalog = load_catalog(None, EngineArgsPolicy::AcceptAll).unwrap();
    let rec_entries: Vec<eva_recommend::CatalogEntry> = catalog
        .entries
        .iter()
        .map(CatalogEntry::to_recommend_entry)
        .collect();
    let mac = eva_recommend::Hardware {
        backend: Backend::Metal,
        ram_gib: 48.0,
        memory_gib: Some(48.0),
        free_gib: Some(30.0),
        working_set_gib: Some(37.44),
        gpu_vendor: Some("apple".into()),
        unknown: vec![],
        notes: vec![],
    };
    let advice = eva_recommend::recommend(&mac, &rec_entries, None);
    let chosen = advice.pick.expect("should pick a model for M3 Max 48 GB");
    assert_eq!(chosen.entry.id, "metal-36-qwen3.8-q4");
    assert_eq!(
        chosen.entry.evidence,
        Some(Evidence::Trial(TrialEvidence {
            machine: Some("an M3 Max 48 GB".into()),
            peak_memory_gib: Some(24.1),
            context: Some(32768),
            tool_call: Some("passed".into()),
            file: None,
        }))
    );
    let alt_ids: Vec<&str> = advice
        .alternatives
        .iter()
        .map(|a| a.entry.id.as_str())
        .collect();
    assert_eq!(alt_ids, vec!["metal-32-qwen3.8-iq3", "metal-32-inkling-q4"]);
}

#[test]
fn test_entry_join() {
    let tmp = TempDir::new("entry-join");
    let root = evidence_root(tmp.path());
    let mut data = fixture();
    data["picks"][4]["settings"]["vision"] = json!(true);
    data["picks"][4]["settings"]["surprise"] = json!("ignored");

    let catalog = parse_catalog(&data, Some(&root), EngineArgsPolicy::AcceptAll).unwrap();
    assert_eq!(
        catalog.meta,
        CatalogMeta {
            schema: 1,
            updated: "2026-11-22".into(),
            engine_build: "b12633".into(),
        }
    );
    assert_eq!(catalog.entries[0].id, "alpha-q8");
    let joined = by_id(catalog.entries);

    let adapted = &joined["alpha-pi"];
    let adapted_names: Vec<&str> = adapted.files.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(
        adapted_names,
        vec![
            "Alpha-Q4-00001-of-00002.gguf",
            "Alpha-Q4-00002-of-00002.gguf",
            "chat_template.jinja",
            "Alpha-pi-lora-F16.gguf",
        ]
    );
    assert_eq!(
        adapted.files[3],
        CatalogFile {
            repo: "hub/Alpha-adapted".into(),
            revision: REV_OTHER.into(),
            path: "adapters/Alpha-pi-lora-F16.gguf".into(),
            name: "Alpha-pi-lora-F16.gguf".into(),
            bytes: 30,
            sha256: Some(sha('c')),
            role: FileRole::Lora,
        }
    );
    assert_eq!(adapted.files[0].repo, "org/Alpha-GGUF");
    assert_eq!(adapted.files[0].revision, REV);
    assert!(adapted.files[2].sha256.is_none());
    assert_eq!(
        (adapted.download_bytes, adapted.resident_bytes, adapted.lora_bytes),
        (1480, 1000, 30)
    );
    assert_eq!(
        adapted.settings,
        CatalogSettings {
            engine: "llama.cpp".into(),
            kv: "auto".into(),
            draft: false,
            lora: true,
            vision: false,
            context: 131072,
            thinking: Some("off".into()),
            engine_args: None,
        }
    );
    assert_eq!(
        adapted.extras,
        vec![MemoryExtra {
            label: "Draft head".into(),
            gib: 0.5,
        }]
    );
    assert_eq!(
        adapted.memory_model,
        CatalogMemoryModel::Formula {
            kv_kib_per_token: 64.0,
            kv_fixed_gib: 0.0,
            compute_gib: 1.0,
            compute_gib_metal: 2.0,
            token_overhead_bytes: 0.0,
        }
    );
    assert_eq!(
        (
            adapted.model.as_str(),
            adapted.label.as_str(),
            adapted.licence.as_str(),
            adapted.licence_note.as_str()
        ),
        ("alpha-q4", "Alpha Q4", "Apache-2.0", "")
    );
    assert_eq!(adapted.tool_calling, ToolCalling::Ok);

    let plain = &joined["alpha-q8"];
    let plain_roles: Vec<FileRole> = plain.files.iter().map(|f| f.role).collect();
    assert_eq!(
        plain_roles,
        vec![FileRole::Weights, FileRole::Weights, FileRole::Companion]
    );
    assert_eq!((plain.download_bytes, plain.lora_bytes), (1450, 0));

    let seeing = &joined["alpha-peak"];
    assert_eq!(seeing.files.last().unwrap().name, "mmproj-Alpha.gguf");
    assert_eq!(seeing.download_bytes, 1520);
    assert_eq!(
        seeing.memory_model,
        CatalogMemoryModel::Measured { need_gib: 3.5 }
    );

    let packed = &joined["beta-fp8"];
    assert_eq!(packed.memory_model, CatalogMemoryModel::Tier);
    assert_eq!(packed.settings.engine, "Strata");
    assert_eq!(packed.settings.kv, "fp8");
    assert_eq!(packed.licence_note, "Read the Beta terms before you use it.");
    assert_eq!(packed.backends, vec![Backend::Cuda]);
    assert_eq!(packed.min_memory_gib, 16.0);
}

#[test]
fn test_installed_by_size() {
    let tmp = TempDir::new("installed-size");
    let root = evidence_root(tmp.path());
    let catalog = parse_catalog(&fixture(), Some(&root), EngineArgsPolicy::AcceptAll).unwrap();
    let item = entry(&catalog, "alpha-q8").unwrap();
    let library = tmp.path().join("models");
    let folder = library.join("org--Alpha-GGUF");

    assert_eq!(destination(&item, &library).unwrap(), folder);
    assert_eq!(
        installed(&item, &library).unwrap(),
        InstalledStatus {
            installed: false,
            model: String::new(),
            have_bytes: 0,
            total_bytes: 1450,
        }
    );

    fs::create_dir_all(&folder).unwrap();
    let first = folder.join("Alpha-Q4-00001-of-00002.gguf");
    fs::write(
        folder.join("Alpha-Q4-00001-of-00002.gguf.part"),
        vec![b'x'; 300],
    )
    .unwrap();
    assert_eq!(installed(&item, &library).unwrap().have_bytes, 300);

    fs::write(folder.join("chat_template.jinja.part"), vec![b'x'; 90]).unwrap();
    assert_eq!(installed(&item, &library).unwrap().have_bytes, 350);

    fs::write(&first, vec![b'x'; 999]).unwrap();
    fs::write(
        folder.join("Alpha-Q4-00002-of-00002.gguf"),
        vec![b'x'; 400],
    )
    .unwrap();
    fs::write(folder.join("chat_template.jinja"), vec![b'x'; 50]).unwrap();
    let partial = installed(&item, &library).unwrap();
    assert_eq!((partial.installed, partial.have_bytes), (false, 750));

    fs::write(&first, vec![b'x'; 1000]).unwrap();
    assert_eq!(
        installed(&item, &library).unwrap(),
        InstalledStatus {
            installed: true,
            model: first.to_string_lossy().into_owned(),
            have_bytes: 1450,
            total_bytes: 1450,
        }
    );
}

#[test]
fn test_load_catalog_reads_the_file_and_allow_list() {
    let tmp = TempDir::new("load-from-path");
    let root = evidence_root(tmp.path());
    let path = root.join("model_catalog.json");

    // Missing file, invalid JSON, and wrong root type all return Damaged
    assert!(matches!(
        load_catalog_from_path(&path, None, EngineArgsPolicy::RejectAll),
        Err(CatalogError::Damaged { .. })
    ));
    for text in ["{not json", "[]"] {
        fs::write(&path, text).unwrap();
        assert!(matches!(
            load_catalog_from_path(&path, None, EngineArgsPolicy::RejectAll),
            Err(CatalogError::Damaged { .. })
        ));
    }

    fs::write(&path, serde_json::to_string(&fixture()).unwrap()).unwrap();
    let without_args = by_id(
        load_catalog_from_path(&path, None, EngineArgsPolicy::RejectAll)
            .unwrap()
            .entries,
    );
    assert!(without_args["alpha-q8"].settings.engine_args.is_none());

    let loaded = by_id(
        load_catalog_from_path(&path, None, EngineArgsPolicy::Custom(&allow_list))
            .unwrap()
            .entries,
    );
    assert_eq!(
        loaded["alpha-q8"].settings.engine_args,
        Some(vec![
            "--cache-type-k".into(),
            "q8_0".into(),
            "--cache-type-v".into(),
            "q8_0".into(),
        ])
    );
    assert_eq!(loaded["alpha-q8"].status, Status::Measured);
    assert!(!loaded.contains_key("alpha-mmap"));
}

#[test]
fn test_entries_are_copies_and_unknown_ids_are_refused() {
    let tmp = TempDir::new("entries-copies");
    let root = evidence_root(tmp.path());
    let catalog = parse_catalog(&fixture(), Some(&root), EngineArgsPolicy::AcceptAll).unwrap();

    let mut copy_list = entries(&catalog);
    copy_list[0].settings.context = 1;
    assert_eq!(entry(&catalog, "alpha-q8").unwrap().settings.context, 32768);

    let err = entry(&catalog, "gone").unwrap_err();
    assert_eq!(
        err,
        CatalogError::NotFound {
            id: "gone".to_string()
        }
    );
    assert_eq!(
        err.to_string(),
        "That model is no longer in the catalog. Reopen the model list and choose again."
    );
}

// ============================================================================
// Path safety tests (absolute paths, "..", backslashes, library escape)
// ============================================================================

#[test]
fn test_parse_catalog_refuses_unsafe_file_paths() {
    let tmp = TempDir::new("unsafe-paths");
    let root = evidence_root(tmp.path());

    let bad_paths = [
        "/etc/passwd",
        "/tmp/model.gguf",
        "../outside.gguf",
        "sub/../../outside.gguf",
        "sub/..hidden/model.gguf",
        "sub\\model.gguf",
        "C:\\Windows\\model.gguf",
        "C:/Windows/model.gguf",
        ".hidden.gguf",
        "sub/.hidden.gguf",
        "sub//double.gguf",
        "trailing/",
        "",
    ];

    for bad in bad_paths {
        let mut data = fixture();
        data["models"][0]["files"][0]["path"] = json!(bad);
        let err = parse_catalog(&data, Some(&root), EngineArgsPolicy::AcceptAll)
            .expect_err(&format!("path '{bad}' should be rejected"));
        assert!(matches!(err, CatalogError::Damaged { .. }), "{bad}: {err}");
        assert!(err.to_string().contains("alpha-q4"));
        assert!(err.to_string().contains("path"));
    }
}

#[test]
fn test_destination_and_installed_refuse_untrusted_entry_paths() {
    let tmp = TempDir::new("untrusted-entry");
    let root = evidence_root(tmp.path());
    let catalog = parse_catalog(&fixture(), Some(&root), EngineArgsPolicy::AcceptAll).unwrap();
    let library = tmp.path().join("models");

    for bad_repo in ["../escape", "/abs/repo", "org/..evil", "org\\repo", ""] {
        let mut item = entry(&catalog, "alpha-q8").unwrap();
        item.repo = bad_repo.into();
        assert!(
            matches!(destination(&item, &library), Err(CatalogError::UnsafePath { .. })),
            "repo '{bad_repo}' should be refused"
        );
        assert!(
            matches!(installed(&item, &library), Err(CatalogError::UnsafePath { .. })),
            "repo '{bad_repo}' should be refused by installed()"
        );
    }

    for bad_name in [
        "/etc/passwd",
        "../escape.gguf",
        "sub/../../escape.gguf",
        "sub\\escape.gguf",
        "",
    ] {
        let mut item = entry(&catalog, "alpha-q8").unwrap();
        item.files[0].name = bad_name.into();
        assert!(
            matches!(installed(&item, &library), Err(CatalogError::UnsafePath { .. })),
            "file name '{bad_name}' should be refused"
        );
    }
}
