//! A speech server for trying Eva without a model: it counts loud sound. Point `speech_url` under
//! `[recordings]` at it.
//!
//! `cargo run -p eva-voice --example fake_speech_server -- PORT [--slow MS] [--away] [--speaks swedish]`
use std::net::TcpListener;
use std::process::ExitCode;
use std::time::Duration;

use eva_voice::fake::Server;

const USAGE: &str = "fake_speech_server PORT [--slow MS] [--away] [--speaks NAME]";

fn start() -> Option<Server> {
    let mut words = std::env::args().skip(1);
    let port: u16 = words.next()?.parse().ok()?;
    let server = Server::on(TcpListener::bind(("127.0.0.1", port)).ok()?);
    while let Some(word) = words.next() {
        match word.as_str() {
            "--slow" => server.slow(Duration::from_millis(words.next()?.parse().ok()?)),
            "--away" => server.away(true),
            "--speaks" => server.speaks(&words.next()?),
            _ => return None,
        }
    }
    Some(server)
}

fn main() -> ExitCode {
    let Some(server) = start() else {
        eprintln!("{USAGE}");
        return ExitCode::FAILURE;
    };
    println!("{}", server.url());
    loop {
        std::thread::park();
    }
}
