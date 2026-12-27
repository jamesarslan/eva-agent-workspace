//! The faults that other terminal agents had and repaired, each one played against the real
//! program: a pseudo-terminal, a made-up model server, keys with their pieces and pauses.
//! `rig/README.md` says how to use it, `rig/cases.jsonl` holds the cases.
#![cfg(unix)]

#[path = "rig/model.rs"]
mod model;
#[path = "rig/pane.rs"]
mod pane;
#[path = "rig/play.rs"]
mod play;
#[path = "rig/term.rs"]
mod term;

use play::play;
use serde_json::{json, Value};
use std::io::Write;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Duration;

fn cases() -> Vec<Value> {
    let only = std::env::var("EVA_RIG_ONLY").unwrap_or_default();
    let file = std::env::var("EVA_RIG_CASES").unwrap_or_else(|_| concat!(env!("CARGO_MANIFEST_DIR"), "/tests/rig/cases.jsonl").into());
    std::fs::read_to_string(file)
        .expect("the cases")
        .lines()
        .filter(|line| !line.trim().is_empty() && !line.starts_with('#'))
        .map(|line| serde_json::from_str::<Value>(line).unwrap_or_else(|e| panic!("{e}: {line}")))
        .filter(|case| only.is_empty() || only.split(',').any(|part| case["id"].as_str().unwrap().contains(part)))
        .filter(|case| case["only"].as_str().is_none_or(|system| system == std::env::consts::OS))
        .collect()
}

/// Play a case as often as it says: some faults come only at the right moment.
fn runs(case: &Value) -> Result<Duration, play::Fault> {
    let mut last = Duration::ZERO;
    for _ in 0..case["runs"].as_u64().unwrap_or(1) {
        last = play(case)?;
    }
    Ok(last)
}

/// A case that failed gets two more tries: a fault that comes only once is this computer's.
fn all(cases: &[Value]) -> Vec<Value> {
    let (next, done) = (AtomicUsize::new(0), Mutex::new(Vec::new()));
    let out = std::env::var_os("EVA_RIG_OUT").map(|path| std::fs::File::create(path).expect("the file for the results"));
    let side_by_side = std::env::var("EVA_RIG_JOBS").ok().and_then(|n| n.parse().ok()).unwrap_or_else(|| std::thread::available_parallelism().map_or(4, |n| (n.get() / 2).clamp(2, 8)));
    std::thread::scope(|scope| {
        for _ in 0..side_by_side {
            scope.spawn(|| {
                while let Some(case) = cases.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let mut faults = Vec::new();
                    let mut held = None;
                    while held.is_none() && faults.len() < if case["runs"].is_null() { 3 } else { 1 } {
                        match runs(case) {
                            Ok(time) => held = Some(time.as_millis() as u64),
                            Err(fault) => faults.push(json!({ "late": fault.late, "why": fault.why })),
                        }
                        std::thread::sleep(Duration::from_millis(50));
                    }
                    let mark = if held.is_some() { "holds" } else { "FAILS" };
                    eprintln!("{mark} {} {}", case["id"].as_str().unwrap(), if faults.is_empty() { String::new() } else { format!("({} faults)", faults.len()) });
                    let row = json!({ "id": case["id"], "holds": held.is_some(), "ms": held, "faults": faults });
                    if let Some(mut out) = out.as_ref() {
                        out.write_all(format!("{row}\n").as_bytes()).expect("the file for the results");
                    }
                    done.lock().unwrap().push(row);
                }
            });
        }
    });
    let mut done = done.into_inner().unwrap();
    done.sort_by_key(|r| r["id"].to_string());
    done
}

#[test]
fn what_holds_today_still_holds() {
    let cases: Vec<Value> = cases().into_iter().filter(|case| case["today"].is_null() && case["long"].is_null()).collect();
    let bad: Vec<String> = all(&cases).iter().filter(|r| r["holds"] == false).map(|r| format!("{}: {}", r["id"], r["faults"][0]["why"][0].as_str().unwrap_or_default())).collect();
    assert!(bad.is_empty(), "{} of {} cases:\n{}", bad.len(), cases.len(), bad.join("\n\n"));
}

/// Every case, those with a known fault too. `EVA_RIG_OUT` names a file for the reasons.
#[test]
#[ignore = "takes minutes, and is about what is known to be wrong"]
fn every_case() {
    let done = all(&cases());
    println!("{} of {} hold", done.iter().filter(|r| r["holds"] == true).count(), done.len());
}
