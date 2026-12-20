//! One local project addition per connection. No bearer token, URLs or
//! arbitrary API methods travel over this Windows-only channel.

use std::io::{self, Read};
use std::path::Path;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::windows::named_pipe::ClientOptions;

pub const LOCATOR: &str = "run/project.pipe";
pub const MAX_FRAME: usize = 64 * 1024;

pub fn pipe_name(id: &str) -> io::Result<String> {
    if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(io::Error::other("Invalid local project channel"));
    }
    Ok(format!(r"\\.\pipe\eva-project-{id}"))
}

pub async fn read_frame(stream: &mut (impl AsyncRead + Unpin)) -> io::Result<Vec<u8>> {
    let len = stream.read_u32().await? as usize;
    if len == 0 || len > MAX_FRAME {
        return Err(io::Error::other("Invalid project message size"));
    }
    let mut bytes = vec![0; len];
    stream.read_exact(&mut bytes).await?;
    Ok(bytes)
}

pub async fn write_frame(stream: &mut (impl AsyncWrite + Unpin), bytes: &[u8]) -> io::Result<()> {
    if bytes.is_empty() || bytes.len() > MAX_FRAME {
        return Err(io::Error::other("Invalid project message size"));
    }
    stream.write_u32(bytes.len() as u32).await?;
    stream.write_all(bytes).await
}

/// A missing locator means the service is older or local IPC is disabled.
/// Once a request has been attempted, never replay it over HTTP.
pub fn add(dir: &Path, body: &serde_json::Value) -> io::Result<Option<(u16, String)>> {
    let locator = match std::fs::File::open(dir.join(LOCATOR)) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let mut id = String::new();
    locator.take(33).read_to_string(&mut id)?;
    let name = pipe_name(&id)?;
    let bytes = serde_json::to_vec(body)?;
    let exchange = async {
        // Tokio opens local pipes with identification-only security QoS.
        let mut client = loop {
            match ClientOptions::new().open(&name) {
                Ok(pipe) => break pipe,
                Err(e) if e.raw_os_error() == Some(231) => {
                    // ERROR_PIPE_BUSY. The previous transaction is finishing.
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
                Err(e) => return Err(e),
            }
        };
        write_frame(&mut client, &bytes).await?;
        let status = client.read_u16().await?;
        let reply = read_frame(&mut client).await?;
        let _ = client.write_u8(1).await;
        Ok(Some((
            status,
            String::from_utf8(reply).map_err(io::Error::other)?,
        )))
    };
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            tokio::time::timeout(Duration::from_secs(12), exchange)
                .await
                .map_err(|_| {
                    io::Error::new(io::ErrorKind::TimedOut, "Local project request timed out")
                })?
        })
}
