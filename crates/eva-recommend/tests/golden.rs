use eva_recommend::{
    recommend, Backend, CatalogEntry, Evidence, Fit, Hardware, KvPrecision, Recommendation,
    SizingMethod, Status,
};
use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize)]
struct CatalogFixture {
    allowed: Vec<CatalogEntry>,
    everything: Vec<CatalogEntry>,
}

#[derive(Deserialize)]
struct GoldenCase {
    name: String,
    catalog: String,
    engines: Option<Vec<String>>,
    hardware: Hardware,
    expected: Value,
}

fn load_catalog() -> CatalogFixture {
    let raw = include_str!("fixtures/catalog_entries.json");
    serde_json::from_str(raw).expect("valid catalog_entries.json")
}

fn load_golden_cases() -> Vec<GoldenCase> {
    let raw = include_str!("fixtures/golden_cases.json");
    serde_json::from_str(raw).expect("valid golden_cases.json")
}

fn gpu(memory: f64, backend: Backend) -> Hardware {
    Hardware {
        backend,
        ram_gib: 64.0,
        memory_gib: Some(memory),
        free_gib: None,
        working_set_gib: None,
        gpu_vendor: None,
        unknown: Vec::new(),
        notes: Vec::new(),
    }
}

fn mac(ram: f64, working_set: Option<f64>) -> Hardware {
    Hardware {
        backend: Backend::Metal,
        ram_gib: ram,
        memory_gib: Some(ram),
        free_gib: None,
        working_set_gib: working_set,
        gpu_vendor: None,
        unknown: Vec::new(),
        notes: Vec::new(),
    }
}

fn processor(ram: f64) -> Hardware {
    Hardware {
        backend: Backend::Cpu,
        ram_gib: ram,
        memory_gib: Some(ram),
        free_gib: None,
        working_set_gib: None,
        gpu_vendor: None,
        unknown: Vec::new(),
        notes: Vec::new(),
    }
}

fn ids(result: &Recommendation) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(pick) = &result.pick {
        out.push(pick.entry.id.clone());
    }
    for alt in &result.alternatives {
        out.push(alt.entry.id.clone());
    }
    out
}

fn spare(ram: f64) -> f64 {
    if ram > 16.0 {
        8.0
    } else {
        6.0
    }
}

fn has_power_word(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    ["battery", "mains", "power", "speed", "slow", "fast", "token"]
        .iter()
        .any(|word| lower.contains(word))
}

fn has_speed_word(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    if lower.contains("tok/s")
        || lower.contains("token per second")
        || lower.contains("tokens per second")
    {
        return true;
    }
    lower
        .split(|c: char| !c.is_alphanumeric())
        .any(|word| word == "tps")
}

#[test]
fn golden_cases_match_python_exactly() {
    let catalog = load_catalog();
    let cases = load_golden_cases();
    assert!(cases.len() >= 12, "expected at least 12 golden cases");

    for case in cases {
        let entries = match case.catalog.as_str() {
            "allowed" => &catalog.allowed,
            "everything" => &catalog.everything,
            other => panic!("unknown catalog set: {other}"),
        };
        let engine_refs: Option<Vec<&str>> = case
            .engines
            .as_ref()
            .map(|list| list.iter().map(String::as_str).collect());
        let actual = recommend(&case.hardware, entries, engine_refs.as_deref());

        let expected_typed: Recommendation = serde_json::from_value(case.expected.clone())
            .unwrap_or_else(|err| panic!("case {}: invalid expected JSON: {err}", case.name));
        assert_eq!(actual, expected_typed, "typed mismatch on case {}", case.name);

        let actual_json = serde_json::to_value(&actual)
            .unwrap_or_else(|err| panic!("case {}: serialize failed: {err}", case.name));
        assert_eq!(actual_json, case.expected, "JSON mismatch on case {}", case.name);
    }
}

// --- ShippedCatalogTest recommender assertions ---

#[test]
fn test_apple_matrix() {
    let catalog = load_catalog();
    let nine = "qwen3.5-9b-q4_k_m";
    let iq3 = "qwen3.8-27b-ud-iq3_xxs";
    let q4 = "qwen3.8-27b-ud-q4_k_xl";
    let q6 = "qwen3.8-27b-ud-q6_k_xl";
    let q8 = "qwen3.8-27b-q8_0";
    let inkling = "inkling-2-mini-ud-q4_k_xl";

    let others = |ram: f64, ws: Option<f64>| -> Vec<(String, Fit)> {
        recommend(&mac(ram, ws), &catalog.allowed, None)
            .alternatives
            .into_iter()
            .map(|item| (item.entry.model, item.sizing.fit))
            .collect()
    };

    let expected: [(f64, &str, Fit); 9] = [
        (16.0, nine, Fit::Tight),
        (18.0, nine, Fit::Tight),
        (24.0, nine, Fit::Comfortable),
        (32.0, iq3, Fit::Comfortable),
        (36.0, q4, Fit::Tight),
        (48.0, q4, Fit::Comfortable),
        (64.0, q8, Fit::Comfortable),
        (96.0, q8, Fit::Comfortable),
        (128.0, q8, Fit::Comfortable),
    ];

    for (ram, model, fit) in expected {
        let ws = if ram == 48.0 { Some(37.44) } else { None };
        let result = recommend(&mac(ram, ws), &catalog.allowed, None);
        let pick = result.pick.as_ref().expect("expected pick");
        assert_eq!((pick.entry.model.as_str(), pick.sizing.fit), (model, fit), "ram={ram}");
        assert_eq!(pick.entry.status, Status::Suggested, "ram={ram}");
        for item in result.pick.iter().chain(result.alternatives.iter()) {
            if item.sizing.method == SizingMethod::Measured {
                let peak = item.sizing.need_gib.unwrap();
                assert!(peak + spare(ram) <= ram, "ram={ram} id={}", item.entry.id);
            }
        }
    }

    for ram in [36.0, 48.0] {
        let result = recommend(&mac(ram, None), &catalog.allowed, None);
        let pick = result.pick.as_ref().unwrap();
        assert_eq!((pick.entry.settings.context, pick.entry.kv), (32768, KvPrecision::F16));
        assert_eq!(pick.sizing.need_gib, Some(24.1));
        assert!(others(ram, None).iter().any(|(m, _)| m == inkling));
    }

    let mac_sizes = [8.0, 16.0, 18.0, 24.0, 32.0, 36.0, 48.0, 64.0, 96.0, 128.0];
    for ram in mac_sizes {
        let pick = recommend(&mac(ram, None), &catalog.allowed, None).pick.unwrap();
        assert_ne!(pick.entry.model, inkling, "ram={ram}");
    }

    assert!(!others(32.0, None).iter().any(|(m, _)| m == inkling));
    assert_eq!(others(32.0, Some(22.5))[0], (inkling.to_string(), Fit::Tight));

    let roomy = recommend(&mac(64.0, None), &catalog.allowed, None);
    assert!(roomy.alternatives.iter().any(|item| item.entry.model == q6));

    let starter = recommend(&mac(8.0, None), &catalog.allowed, None);
    assert_eq!(starter.pick.as_ref().unwrap().entry.model, "qwen3.5-4b-q4_k_m");
    assert_eq!(starter.pick.as_ref().unwrap().sizing.fit, Fit::Try);
    assert!(starter.alternatives.is_empty());

    let largest = recommend(&mac(96.0, None), &catalog.everything, None);
    assert_eq!(
        largest.pick.as_ref().unwrap().entry.model,
        "qwen3.8-flash-next-gsq-rco-iq3_s"
    );
    assert!(!largest.warnings.is_empty());
}

#[test]
fn test_apple_reasons_state_peak_and_never_a_speed() {
    let catalog = load_catalog();
    let tried = "A suggestion tested on an M3 Max 48 GB, where it loaded, answered and called a tool.";
    let suggested = "A suggestion that has not been run on this hardware.";
    let mac_sizes = [8.0, 16.0, 18.0, 24.0, 32.0, 36.0, 48.0, 64.0, 96.0, 128.0];

    for ram in mac_sizes {
        let ws = if ram == 48.0 { Some(37.44) } else { None };
        let result = recommend(&mac(ram, ws), &catalog.allowed, None);
        let pick = result.pick.as_ref().unwrap();
        let text = &result.reason;
        let need_str = format!("{:.1} GiB", pick.sizing.need_gib.unwrap());
        assert!(text.contains(&need_str), "ram={ram} text={text}");
        assert!(!text.contains(';'), "ram={ram} text={text}");
        assert!(!has_speed_word(text), "ram={ram} text={text}");
        assert!(!has_power_word(text), "ram={ram} text={text}");
        if matches!(pick.entry.evidence, Some(Evidence::Trial(_))) {
            assert!(text.contains("its recorded peak is"), "ram={ram} text={text}");
            assert!(text.ends_with(tried), "ram={ram} text={text}");
        } else {
            assert!(text.contains("it needs an estimated"), "ram={ram} text={text}");
            assert!(text.ends_with(suggested), "ram={ram} text={text}");
        }
    }
}

#[test]
fn test_other_backends_get_a_fitting_pick() {
    let catalog = load_catalog();
    let sizes = [6.0, 8.0, 11.99, 15.99, 23.99, 31.84, 48.0, 96.0];
    for backend in [Backend::Cuda, Backend::Vulkan] {
        for memory in sizes {
            let result = recommend(&gpu(memory, backend), &catalog.allowed, None);
            let pick = result.pick.as_ref().unwrap();
            assert!(
                matches!(pick.sizing.fit, Fit::Comfortable | Fit::Listed),
                "backend={backend:?} memory={memory} fit={:?}",
                pick.sizing.fit
            );
            assert!(pick.entry.backends.contains(&backend));
            assert!(!ids(&result).join(" ").contains("flash-next"));
            assert_eq!(
                result.reason.contains("measured on"),
                pick.entry.status == Status::Measured
            );
        }
    }

    let model = |hw: Hardware| -> String {
        recommend(&hw, &catalog.allowed, None)
            .pick
            .unwrap()
            .entry
            .model
    };

    assert_eq!(model(gpu(23.99, Backend::Cuda)), "qwen3.8-27b-ud-q4_k_xl");
    assert_eq!(model(gpu(31.84, Backend::Cuda)), "inkling-2-mini-sq-20");

    let engines = ["Auto", "llama.cpp", "Custom"];
    let without_strata = recommend(&gpu(31.84, Backend::Cuda), &catalog.allowed, Some(&engines));
    assert_eq!(without_strata.pick.as_ref().unwrap().entry.id, "cuda-32-qwen3.8-pi");

    assert!(recommend(&processor(4.0), &catalog.allowed, None).pick.is_none());
    assert_eq!(model(processor(8.0)), "qwen3.5-4b-q4_k_m");
    assert_eq!(model(processor(32.0)), "qwen3.5-9b-q4_k_m");

    let linux_box_ram = 30.9;
    assert!(linux_box_ram < 31.5);
    assert_eq!(model(processor(linux_box_ram)), "qwen3.5-9b-q4_k_m");
    assert_eq!(model(processor(24.0)), "qwen3.5-4b-q4_k_m");

    let unread = Hardware {
        backend: Backend::Cuda,
        ram_gib: 32.0,
        memory_gib: None,
        free_gib: None,
        working_set_gib: None,
        gpu_vendor: None,
        unknown: Vec::new(),
        notes: Vec::new(),
    };
    assert_eq!(
        recommend(&unread, &catalog.allowed, None)
            .pick
            .as_ref()
            .unwrap()
            .sizing
            .fit,
        Fit::Unknown
    );

    let licensed = recommend(&gpu(64.0, Backend::Cuda), &catalog.everything, None);
    assert_eq!(
        licensed.pick.as_ref().unwrap().entry.model,
        "qwen3.8-flash-next-gsq-rco-iq3_s"
    );
    assert!(licensed
        .warnings
        .iter()
        .any(|line| line.contains("Qwen Community License")));
}
