//! Loopback preview server for Eva's web interface.
//! Run with: `cargo run -p eva-web --example preview`
#![forbid(unsafe_code)]

use eva_web::preview::PreviewServer;

fn main() -> std::io::Result<()> {
    let port = std::env::var("EVA_WEB_PORT").unwrap_or_else(|_| "8787".to_string());
    let addr = format!("127.0.0.1:{port}");
    let server = PreviewServer::bind(&addr)?;
    println!("Eva web preview listening on http://{}", server.local_addr());
    println!("Press Ctrl+C to stop.");
    server.serve_forever()
}
