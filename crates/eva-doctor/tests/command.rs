#![cfg(unix)]

use eva_doctor::env::{run_command, run_command_discard_stdout, CommandOutcome};
use std::time::{Duration, Instant};

const BUDGET: Duration = Duration::from_millis(200);

#[test]
fn a_large_diagnostic_must_not_look_like_a_successful_partial_check() {
    let budget = Duration::from_secs(8);
    // Exactly 1 MiB split between the two pipes is permitted. With one
    // more byte a truncated result could hide the final diagnostic.
    let output = "dd if=/dev/zero bs=1024 count=512 2>/dev/null";
    let command = format!("{output}; ({output}) >&2");
    let result = run_command(&["/bin/sh", "-c", &command], budget);
    assert_eq!(result, (Some(0), String::new()));
    let extra = format!("{command}; printf 1");
    let result = run_command(&["/bin/sh", "-c", &extra], budget);
    assert_eq!(result, (None, String::new()));
}

#[test]
fn an_exited_command_can_leave_stdout_open() {
    // The parent reports success. Its short-lived helper still holds the write end.
    let start = Instant::now();
    let result = run_command(
        &[
            "/bin/sh",
            "-c",
            "printf partial; sleep 2 2>/dev/null & exit 0",
        ],
        BUDGET,
    );
    assert_eq!(result, (None, String::new()));
    assert!(start.elapsed() < Duration::from_millis(1500));
}

#[test]
fn an_exited_command_can_leave_stderr_open() {
    let start = Instant::now();
    let result = run_command_discard_stdout(
        &[
            "/bin/sh",
            "-c",
            "printf partial >&2; sleep 2 >/dev/null & exit 0",
        ],
        BUDGET,
    );
    assert_eq!(result, CommandOutcome::TimedOut);
    assert!(start.elapsed() < Duration::from_millis(1500));
}

#[test]
fn killing_a_timed_out_child_does_not_wait_for_its_helper() {
    let start = Instant::now();
    let result = run_command(
        &["/bin/sh", "-c", "printf partial; sleep 2 & exec sleep 4"],
        BUDGET,
    );
    assert_eq!(result, (None, String::new()));
    assert!(start.elapsed() < Duration::from_millis(1500));
}

#[test]
fn complete_output_keeps_stream_order_and_diagnostic_limit() {
    let budget = Duration::from_secs(5);
    let command = [
        "/bin/sh",
        "-c",
        "printf 'err\\000or' >&2; printf out; exit 7",
    ];
    assert_eq!(
        run_command(&command, budget),
        (Some(7), "out\nerror".into())
    );

    // Once stderr reaches its cap, an open write end must not delay the verdict.
    let result = run_command_discard_stdout(
        &[
            "/bin/sh",
            "-c",
            "printf discarded; printf '%065536d' 0 >&2; sleep 2 & exit 7",
        ],
        Duration::from_secs(1),
    );
    assert_eq!(
        result,
        CommandOutcome::Exited {
            code: 7,
            stderr: "0".repeat(64 * 1024),
        }
    );
}
