use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::host::{CommandError, MachineHost, ProcessInfo};
use crate::identity::{explain, identifier, sha256_prefix16, target, validate_port};
use crate::{MachineError, Machines, NODE_PORT, NO_SSH};

/// Saved state for a single loopback SSH forward (`tunnel*.json`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TunnelRecord {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remote: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub born: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<u64>,
}

/// Saved link row in `machine-links.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkRecord {
    pub host: String,
    pub remote_port: u16,
    #[serde(default)]
    pub managed: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub base_path: String,
}

/// Summary of a loopback forward started by Eva.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForwardEntry {
    pub host: String,
    pub remote_port: u16,
    pub local_port: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub born: Option<u64>,
    pub running: bool,
}

/// Outcome of ending a single loopback forward with `Machines::unforward`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum UnforwardOutcome {
    /// Stopped the live SSH process Eva started and removed its record.
    Stopped { local_port: u16, pid: u32 },
    /// No live Eva-owned SSH process was running (or the PID now belongs to
    /// another program); removed the stale record without signaling any process.
    RemovedStale {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        local_port: Option<u16>,
    },
    /// No forward record existed for `(host, remote_port)`.
    NotFound,
}

fn remote_port_from_tunnel_path(path: &Path) -> Option<u16> {
    let name = path.file_name()?.to_str()?;
    if name == "tunnel.json" {
        return Some(NODE_PORT);
    }
    let rest = name.strip_prefix("tunnel-")?.strip_suffix(".json")?;
    rest.parse::<u16>().ok().filter(|&p| p > 0)
}

/// Deterministic 16-char hex link identifier for `(host, remote_port)`.
pub fn link_id(host: &str, remote_port: u16) -> Result<String, MachineError> {
    let valid = target(host)?;
    let input = format!("{valid}:{remote_port}");
    Ok(sha256_prefix16(input.as_bytes()))
}

/// Tunnel record filename for `remote_port`.
pub fn slot_name(remote_port: u16) -> String {
    if remote_port == NODE_PORT {
        "tunnel.json".to_string()
    } else {
        format!("tunnel-{remote_port}.json")
    }
}

/// Tunnel record filename for a `LinkRecord`.
pub fn record_name(link: &LinkRecord) -> String {
    if link.managed {
        "tunnel.json".to_string()
    } else {
        slot_name(link.remote_port)
    }
}

fn is_valid_port_value(v: &Value) -> Option<u16> {
    let n = v.as_u64()?;
    if n > 0 && n < 65536 {
        Some(n as u16)
    } else {
        None
    }
}

impl<H: MachineHost> Machines<H> {
    pub(crate) fn links_path(&self) -> PathBuf {
        self.data_dir.join("machine-links.json")
    }

    /// Return valid link rows from `machine-links.json`, ignoring damaged rows.
    pub fn links(&self) -> BTreeMap<String, LinkRecord> {
        let Ok(bytes) = self.host.read_file(&self.links_path()) else {
            return BTreeMap::new();
        };
        let Ok(Value::Object(map)) = serde_json::from_slice::<Value>(&bytes) else {
            return BTreeMap::new();
        };
        let mut out = BTreeMap::new();
        for (ident, row) in map {
            let Some(obj) = row.as_object() else {
                continue;
            };
            let Some(host) = obj.get("host").and_then(Value::as_str) else {
                continue;
            };
            if target(host).is_err() {
                continue;
            }
            let Some(remote_port) = obj.get("remote_port").and_then(is_valid_port_value) else {
                continue;
            };
            let managed = obj.get("managed").and_then(Value::as_bool).unwrap_or(false);
            let kind = obj
                .get("kind")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let base_path = obj
                .get("base_path")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            out.insert(
                ident,
                LinkRecord {
                    host: host.to_string(),
                    remote_port,
                    managed,
                    kind,
                    base_path,
                },
            );
        }
        out
    }

    pub(crate) fn set_link(&self, ident: &str, row: Option<LinkRecord>) -> Result<(), MachineError> {
        let mut rows = self.links();
        match row {
            Some(r) => {
                rows.insert(ident.to_string(), r);
            }
            None => {
                rows.remove(ident);
            }
        }
        let json = serde_json::to_vec_pretty(&rows)
            .map_err(|e| MachineError::Message(e.to_string()))?;
        self.host
            .write_file_atomic(&self.links_path(), &json)
            .map_err(|e| MachineError::Message(e.to_string()))?;
        Ok(())
    }

    pub(crate) fn load_tunnel(&self, path: &PathBuf) -> TunnelRecord {
        let Ok(bytes) = self.host.read_file(path) else {
            return TunnelRecord::default();
        };
        let Ok(Value::Object(obj)) = serde_json::from_slice::<Value>(&bytes) else {
            return TunnelRecord::default();
        };
        let port = obj.get("port").and_then(is_valid_port_value);
        let remote = obj.get("remote").and_then(is_valid_port_value);
        let pid = obj
            .get("pid")
            .and_then(Value::as_u64)
            .and_then(|v| u32::try_from(v).ok())
            .filter(|&p| p > 0);
        let born = obj.get("born").and_then(Value::as_f64).filter(|b| b.is_finite());
        let started_at = obj
            .get("started_at")
            .and_then(Value::as_u64)
            .filter(|&s| s > 0);
        TunnelRecord {
            port,
            remote,
            pid,
            born,
            started_at,
        }
    }

    pub(crate) fn write_tunnel(&self, path: &PathBuf, rec: &TunnelRecord) -> Result<(), MachineError> {
        let json =
            serde_json::to_vec_pretty(rec).map_err(|e| MachineError::Message(e.to_string()))?;
        self.host
            .write_file_atomic(path, &json)
            .map_err(|e| MachineError::Message(e.to_string()))
    }

    /// Return process metadata if `rec` refers to a live `ssh` process started
    /// by this program (matching PID, creation time within 20ms, name `ssh` or
    /// `ssh.exe`, and not a zombie). Never matches another program's process.
    pub fn owned_tunnel(&self, rec: &TunnelRecord) -> Option<ProcessInfo> {
        let pid = rec.pid.filter(|&p| p > 0)?;
        let born = rec.born.filter(|b| b.is_finite())?;
        let proc = self.host.inspect_process(pid)?;
        let name_lower = proc.name.to_ascii_lowercase();
        // Windows exposes 100 ns ticks. Only allow for JSON round-off
        // there, even when two SSH processes start within the same tick
        // of a lower-resolution platform clock.
        let tolerance = if name_lower == "ssh.exe" { 0.000002 } else { 0.02 };
        if (proc.create_time_secs - born).abs() < tolerance
            && (name_lower == "ssh" || name_lower == "ssh.exe")
            && !proc.is_zombie
        {
            Some(proc)
        } else {
            None
        }
    }

    pub(crate) fn stop_ssh(&self, process: &ProcessInfo) -> Result<(), MachineError> {
        self.host.stop_forward(process, Duration::from_secs(3)).map_err(|error| {
            MachineError::Message(format!("Could not stop the SSH forward. {error}"))
        })
    }

    /// Pick a free loopback port, preferring `preferred` when it is in
    /// `1024..=65535` and available.
    pub fn free_port(&self, preferred: Option<u16>) -> Result<u16, MachineError> {
        let valid_pref = preferred.filter(|&p| p >= 1024);
        self.host
            .bind_free_port(valid_pref)
            .map_err(MachineError::Message)
    }

    /// Build the exact `ssh` command line for a 127.0.0.1-only loopback forward
    /// without starting any process or creating directories.
    pub fn forward_argv(
        &self,
        host: &str,
        remote_port: u16,
        local_port: u16,
    ) -> Result<Vec<String>, MachineError> {
        let clean = target(host)?;
        validate_port(remote_port)?;
        validate_port(local_port)?;
        let mut argv = self.ssh_args_inner(clean, false, false)?;
        argv.extend([
            "-NT".to_string(),
            "-o".to_string(),
            "ExitOnForwardFailure=yes".to_string(),
            "-L".to_string(),
            format!("127.0.0.1:{local_port}:127.0.0.1:{remote_port}"),
            clean.to_string(),
        ]);
        Ok(argv)
    }

    /// Open or reuse a loopback forward to `remote_port` on `host`, optionally
    /// requiring a specific `local_port` (refusing if that port is already taken).
    pub fn forward_with_local_port(
        &self,
        host: &str,
        remote_port: u16,
        local_port: Option<u16>,
    ) -> Result<u16, MachineError> {
        let clean = target(host)?;
        validate_port(remote_port)?;
        if let Some(req) = local_port {
            if req < 1024 {
                return Err(MachineError::Message(
                    "Choose a local port from 1024 to 65535.".to_string(),
                ));
            }
        }

        let folder = self
            .identity(clean)?
            .parent()
            .expect("identity has parent")
            .to_path_buf();
        let path = folder.join(slot_name(remote_port));
        let rec = self.load_tunnel(&path);
        let live = self.owned_tunnel(&rec);

        if live.is_some() && rec.remote.unwrap_or(remote_port) == remote_port {
            if let Some(existing_port) = rec.port.filter(|&p| p > 0) {
                if local_port.is_none() || local_port == Some(existing_port) {
                    self.ensure_link_row(clean, remote_port)?;
                    return Ok(existing_port);
                }
            }
        }

        let port = match local_port {
            Some(req) => {
                let bound = self
                    .host
                    .bind_free_port(Some(req))
                    .map_err(MachineError::Message)?;
                if bound != req {
                    return Err(MachineError::Message(format!(
                        "Local port {req} is already in use on 127.0.0.1; choose another port or omit --local-port."
                    )));
                }
                req
            }
            None => self.free_port(rec.port)?,
        };

        if let Some(proc) = live {
            self.stop_ssh(&proc)?;
        }

        let started_port = self.spawn_and_wait_forward(clean, remote_port, port, &path)?;
        self.ensure_link_row(clean, remote_port)?;
        Ok(started_port)
    }

    fn ensure_link_row(&self, host: &str, remote_port: u16) -> Result<(), MachineError> {
        let ident = link_id(host, remote_port)?;
        if !self.links().contains_key(&ident) {
            self.set_link(
                &ident,
                Some(LinkRecord {
                    host: host.to_string(),
                    remote_port,
                    managed: false,
                    kind: String::new(),
                    base_path: String::new(),
                }),
            )?;
        }
        Ok(())
    }

    fn spawn_and_wait_forward(
        &self,
        host: &str,
        remote_port: u16,
        port: u16,
        path: &PathBuf,
    ) -> Result<u16, MachineError> {
        let idle = TunnelRecord {
            port: Some(port),
            remote: Some(remote_port),
            pid: None,
            born: None,
            started_at: None,
        };

        let argv = self.forward_argv(host, remote_port, port)?;
        let log_path = path.with_extension("log");
        let child = self
            .host
            .spawn_forward(&argv, &log_path)
            .map_err(|err| match err {
                CommandError::NotFound => MachineError::Message(NO_SSH.to_string()),
                CommandError::Timeout => {
                    MachineError::Message("SSH forward spawn timed out.".to_string())
                }
                CommandError::Io(msg) => MachineError::Message(msg),
            })?;

        let born = self
            .host
            .inspect_process(child.pid)
            .map(|p| p.create_time_secs)
            .unwrap_or(0.0);
        let started_at = {
            let now = self.host.now_unix_secs();
            (now > 0).then_some(now)
        };

        if let Err(error) = self.write_tunnel(
            path,
            &TunnelRecord {
                port: Some(port),
                remote: Some(remote_port),
                pid: Some(child.pid),
                born: Some(born),
                started_at,
            },
        ) {
            self.host.end_child(&child, Duration::from_secs(3));
            return Err(error);
        }

        for _ in 0..50 {
            if self.host.poll_child(&child).is_some() {
                self.write_tunnel(path, &idle)?;
                let log = self
                    .host
                    .read_file(&log_path)
                    .map(|b| String::from_utf8_lossy(&b).into_owned())
                    .unwrap_or_default();
                return Err(MachineError::Unreachable {
                    message: explain(host, 255, &log),
                    cause: crate::cause::cause(&log),
                });
            }
            let state = self.host.pid_listening_on_port(child.pid, port);
            // A connect check alone cannot tell ssh's listener from another
            // program's, so ssh must still be alive after it.
            if state == Some(true)
                || (state.is_none()
                    && self.host.port_accepts(port)
                    && self.host.poll_child(&child).is_none())
            {
                if !self.host.probe_forward_target(port, &log_path) {
                    self.host.end_child(&child, Duration::from_secs(3));
                    let _ = self.host.remove_file(path);
                    let _ = self.host.remove_file(&log_path);
                    return Err(MachineError::port_closed(host, remote_port));
                }
                return Ok(port);
            }
            self.host.sleep_ms(200);
        }

        self.host.end_child(&child, Duration::from_secs(3));
        self.write_tunnel(path, &idle)?;
        Err(MachineError::Unreachable {
            message: format!(
                "The SSH forward to {host} did not open within 10 seconds; check the connection, then retry."
            ),
            cause: crate::Cause::NoAnswer,
        })
    }

    /// Open or reuse a loopback forward to `remote_port` on `host`.
    pub fn forward(
        &self,
        host: &str,
        remote_port: u16,
        record: Option<&str>,
    ) -> Result<u16, MachineError> {
        let folder = self
            .identity(host)?
            .parent()
            .expect("identity has parent")
            .to_path_buf();
        let file_name = record
            .map(ToString::to_string)
            .unwrap_or_else(|| slot_name(remote_port));
        let path = folder.join(file_name);

        let rec = self.load_tunnel(&path);
        let live = self.owned_tunnel(&rec);
        if live.is_some() && rec.remote.unwrap_or(remote_port) == remote_port {
            if let Some(port) = rec.port.filter(|&p| p > 0) {
                return Ok(port);
            }
        }
        if let Some(proc) = live {
            self.stop_ssh(&proc)?;
        }

        let port = self.free_port(rec.port)?;
        self.spawn_and_wait_forward(host, remote_port, port, &path)
    }

    /// Return all forward records for a single `host`, sorted by remote port.
    pub fn forwards_for(&self, host: &str) -> Vec<ForwardEntry> {
        let Ok(clean) = target(host) else {
            return Vec::new();
        };
        let Ok(id) = identifier(clean) else {
            return Vec::new();
        };
        let folder = self.data_dir.join("ssh").join(id);
        let Ok(files) = self.host.list_tunnel_files(&folder) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        // The way to the Eva there comes and goes by itself. It is nobody's forward to list or end.
        for path in files.into_iter().filter(|path| !path.ends_with(crate::eva_way::RECORD)) {
            let rec = self.load_tunnel(&path);
            let Some(local_port) = rec.port.filter(|&p| p > 0) else {
                continue;
            };
            let Some(remote_port) = rec
                .remote
                .filter(|&p| p > 0)
                .or_else(|| remote_port_from_tunnel_path(&path))
            else {
                continue;
            };
            let running = self.owned_tunnel(&rec).is_some();
            let born = rec
                .started_at
                .filter(|&s| s > 0)
                .or_else(|| {
                    rec.born
                        .filter(|b| b.is_finite() && *b > 0.0)
                        .map(|b| b as u64)
                });
            out.push(ForwardEntry {
                host: clean.to_string(),
                remote_port,
                local_port,
                pid: rec.pid,
                born,
                running,
            });
        }
        out.sort_by_key(|e| (e.remote_port, e.local_port));
        out
    }

    /// List all forwards started by Eva across all saved computers and links,
    /// sorted by host and remote port.
    pub fn list_forwards(&self) -> Vec<ForwardEntry> {
        let mut hosts: BTreeSet<String> = self.labels().into_keys().collect();
        for link in self.links().into_values() {
            hosts.insert(link.host);
        }
        let mut out = Vec::new();
        for host in hosts {
            out.extend(self.forwards_for(&host));
        }
        out.sort_by(|a, b| {
            a.host
                .cmp(&b.host)
                .then_with(|| a.remote_port.cmp(&b.remote_port))
        });
        out
    }

    /// Return the number of currently running Eva-owned forwards for `host`.
    pub fn open_forward_count(&self, host: &str) -> usize {
        self.forwards_for(host)
            .into_iter()
            .filter(|f| f.running)
            .count()
    }

    /// End a single forward for `(host, remote_port)`.
    ///
    /// Only stops the process when `owned_tunnel` confirms it is still the live
    /// `ssh` process Eva started. Stale records (exited process, missing PID, or
    /// PID reused by another program) are removed without signaling any process.
    pub fn unforward(
        &self,
        host: &str,
        remote_port: u16,
    ) -> Result<UnforwardOutcome, MachineError> {
        let clean = target(host)?;
        validate_port(remote_port)?;
        let folder = self.data_dir.join("ssh").join(identifier(clean)?);
        let record = slot_name(remote_port);
        let path = folder.join(&record);
        let ident = link_id(clean, remote_port)?;
        let has_file = self.host.file_exists(&path);
        let has_link = self.links().contains_key(&ident);
        if !has_file && !has_link {
            return Ok(UnforwardOutcome::NotFound);
        }

        let rec = self.load_tunnel(&path);
        let outcome = if let Some(proc) = self.owned_tunnel(&rec) {
            self.stop_ssh(&proc)?;
            UnforwardOutcome::Stopped {
                local_port: rec.port.unwrap_or(0),
                pid: proc.pid,
            }
        } else {
            UnforwardOutcome::RemovedStale {
                local_port: rec.port,
            }
        };

        let _ = self.host.remove_file(&path);
        let _ = self.host.remove_file(&path.with_extension("log"));
        if has_link {
            self.set_link(&ident, None)?;
        }
        Ok(outcome)
    }

    /// Stop one or all owned forwards for `host`, preserving the local port in
    /// the record for the next forward.
    pub fn disconnect(&self, host: &str, record: Option<&str>) -> Result<(), MachineError> {
        let folder = self
            .identity(host)?
            .parent()
            .expect("identity has parent")
            .to_path_buf();
        let paths = match record {
            Some(name) => vec![folder.join(name)],
            None => self
                .host
                .list_tunnel_files(&folder)
                .map_err(|e| MachineError::Message(e.to_string()))?,
        };
        for path in paths {
            let rec = self.load_tunnel(&path);
            if let Some(proc) = self.owned_tunnel(&rec) {
                self.stop_ssh(&proc)?;
            }
            if let Some(port) = rec.port.filter(|&p| p > 0) {
                self.write_tunnel(
                    &path,
                    &TunnelRecord {
                        port: Some(port),
                        remote: rec.remote,
                        pid: None,
                        born: None,
                        started_at: None,
                    },
                )?;
            } else {
                let _ = self.host.remove_file(&path);
            }
        }
        Ok(())
    }

    /// Close the forward to one attached port, remove its tunnel record and
    /// log, and forget its link entry.
    pub fn drop_forward(&self, host: &str, remote_port: u16) -> Result<(), MachineError> {
        let clean = target(host)?;
        let record = slot_name(remote_port);
        self.disconnect(clean, Some(&record))?;
        let folder = self
            .identity(clean)?
            .parent()
            .expect("identity has parent")
            .to_path_buf();
        let path = folder.join(&record);
        let _ = self.host.remove_file(&path);
        let _ = self.host.remove_file(&path.with_extension("log"));
        let ident = link_id(clean, remote_port)?;
        self.set_link(&ident, None)?;
        Ok(())
    }
}
