//! `eva-ears`: started by Eva and ended by her. See the library of this crate.
#![forbid(unsafe_code)]
use std::collections::HashMap;
use std::net::TcpListener;
use std::path::Path;
use std::process::ExitCode;
use std::sync::atomic::AtomicBool;

use eva_ears::library::Ear;
use eva_ears::server::{end, serve, Hears};
use eva_voice::engine::RATE;

const USE: &str = "Eva starts this program herself to write English speech down.\n\
    eva-ears --library <FOLDER> --model <FILE> --port <PORT> [--request-path <PATH>] [--threads <N>]";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--version" | "-V") => {
            println!("eva-ears {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        None | Some("--help" | "-h") => {
            println!("{USE}");
            ExitCode::SUCCESS
        }
        _ => match run(&args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(why) => {
                eprintln!("{why}");
                ExitCode::FAILURE
            }
        },
    }
}

fn run(args: &[String]) -> Result<(), String> {
    let given: HashMap<&str, &str> = args.chunks_exact(2).map(|two| (two[0].as_str(), two[1].as_str())).collect();
    let need = |name: &str| given.get(name).copied().ok_or(USE);
    let port: u16 = need("--port")?.parse().map_err(|_| USE)?;
    let threads = given.get("--threads").and_then(|n| n.parse().ok()).unwrap_or(4);
    let mut ear = Ear::open(Path::new(need("--library")?), Path::new(need("--model")?), threads)?;
    // The first run of all prepares the graphics card, so that nobody has to wait for it.
    ear.hear(&[0; RATE as usize], "en", &|| false).map_err(|_| "The model does not run.")?;
    // Only for this computer, whatever anybody asks for.
    let listener = TcpListener::bind(("127.0.0.1", port)).map_err(|why| why.to_string())?;
    let (at, over) = (listener.local_addr().map_err(|why| why.to_string())?, AtomicBool::new(false));
    std::thread::scope(|scope| {
        #[cfg(unix)]
        scope.spawn(|| {
            // Without Eva nobody would end this program.
            let eva = std::os::unix::process::parent_id();
            while std::os::unix::process::parent_id() == eva {
                std::thread::sleep(std::time::Duration::from_secs(1));
            }
            end(&over, at);
        });
        serve(&listener, given.get("--request-path").copied().unwrap_or_default(), &mut ear, &over);
    });
    Ok(())
}
