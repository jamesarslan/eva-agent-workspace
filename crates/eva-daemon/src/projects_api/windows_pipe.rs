//! Separate Windows channels for `eva project add` and peer Work.
//! A loopback HTTP request, including one through a tunnel, is never local proof.

use super::{api_add_project, ProjectsState};
use crate::caller::{Door, Peer};
use axum::{body::Bytes, extract::State, http::HeaderMap};
use eva_local::windows_projects::{read_frame, write_frame, Channel, MAX_FRAME};
use std::io::{self, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
use windows_sys::Win32::Foundation::LocalFree;
use windows_sys::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_DELETE_ON_CLOSE, FILE_SHARE_READ};
use windows_sys::Win32::System::Pipes::GetNamedPipeClientProcessId;

fn bind(name: &str, first: bool, count: usize) -> io::Result<NamedPipeServer> {
    // Protected DACL with a single allow entry for the object's owner (OW).
    // The default Windows pipe descriptor also grants read access to Everyone.
    let mut descriptor = std::ptr::null_mut();
    // SAFETY: the string is NUL terminated. Windows allocates the descriptor
    // and only borrows it during CreateNamedPipe. Both pointers remain valid
    // through that call and the descriptor is released on either outcome.
    unsafe {
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            windows_sys::core::w!("D:P(A;;GA;;;OW)"),
            SDDL_REVISION_1,
            &mut descriptor,
            std::ptr::null_mut(),
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        let mut attrs = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor,
            bInheritHandle: 0,
        };
        let result = ServerOptions::new()
            .first_pipe_instance(first)
            .max_instances(count)
            .reject_remote_clients(true)
            .create_with_security_attributes_raw(name, std::ptr::addr_of_mut!(attrs).cast());
        LocalFree(descriptor);
        result
    }
}

pub(crate) fn enabled(cfg: &super::EvaConfig) -> bool {
    cfg.server.local_socket && cfg.server.cf_access_allowed_emails.is_empty()
}

pub(crate) fn start(state: ProjectsState, door: Door) -> io::Result<tokio::task::JoinHandle<()>> {
    if !state.on_computer || !enabled(&state.cfg) {
        return Err(io::Error::other("Local project access is disabled"));
    }
    listen(Service::Project(state), door)
}

pub(crate) fn start_work(
    state: crate::AppState,
    door: Door,
) -> io::Result<tokio::task::JoinHandle<()>> {
    if !enabled(&state.cfg) || state.work_sessions.is_none() {
        return Err(io::Error::other("Local Work access is disabled"));
    }
    listen(Service::Work(state), door)
}

#[derive(Clone)]
enum Service {
    Project(ProjectsState),
    Work(crate::AppState),
}

fn listen(service: Service, door: Door) -> io::Result<tokio::task::JoinHandle<()>> {
    // A long poll or single command must leave room for an approval, a new
    // message or a stop. Keep a bounded set of owner-only instances open.
    let (channel, data, count, timeout) = match &service {
        Service::Project(state) => (
            Channel::Project,
            state.db.data_dir(),
            1,
            Duration::from_secs(8),
        ),
        Service::Work(state) => (
            Channel::Work,
            state.db.data_dir(),
            8,
            Duration::from_secs(40),
        ),
    };
    let id = uuid::Uuid::new_v4().simple().to_string();
    let name = channel.pipe_name(&id)?;
    let pipes = (0..count)
        .map(|n| bind(&name, n == 0, count))
        .collect::<io::Result<Vec<_>>>()?;
    std::fs::create_dir_all(data.join("run"))?;
    // This file only tells the CLI where to connect. The OS checks the caller
    // and deletes the locator on exit, including a forced service restart.
    let mut locator = std::fs::File::options()
        .create_new(true)
        .write(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_DELETE_ON_CLOSE)
        .open(data.join(channel.locator()))?;
    locator.write_all(id.as_bytes())?;
    Ok(tokio::spawn(async move {
        let _locator = locator;
        let mut listeners = tokio::task::JoinSet::new();
        for mut pipe in pipes {
            let (service, door) = (service.clone(), door.clone());
            listeners.spawn(async move {
                while pipe.connect().await.is_ok() {
                    let request = serve_one(&mut pipe, channel, service.clone(), door.clone());
                    let _ = tokio::time::timeout(timeout, request).await;
                    if pipe.disconnect().is_err() {
                        break;
                    }
                }
            });
        }
        while listeners.join_next().await.is_some() {}
    }))
}

/// The program that opened the other end.
fn at_the_other_end(pipe: &NamedPipeServer) -> Peer {
    let mut pid = 0;
    // SAFETY: the pipe is open during the call, and Windows writes one number.
    let told = unsafe { GetNamedPipeClientProcessId(pipe.as_raw_handle(), &mut pid) };
    Peer((told != 0 && pid != 0).then_some(pid))
}

async fn serve_one(
    pipe: &mut NamedPipeServer,
    channel: Channel,
    service: Service,
    door: Door,
) -> io::Result<()> {
    let bytes = read_frame(pipe, channel.request_limit()).await?;
    if let Some(why) = door.refuses_on_pipe(at_the_other_end(pipe)).await {
        let refused = serde_json::json!({ "error": why, "code": "started_by_an_agent" });
        return answer(pipe, channel, 403, refused.to_string().as_bytes()).await;
    }
    let request: serde_json::Value = serde_json::from_slice(&bytes)?;
    let state = match service {
        Service::Work(state) => {
            let reply = crate::other_evas::work_from_pipe(state, request).await;
            return answer(pipe, channel, 200, &serde_json::to_vec(&reply)?).await;
        }
        Service::Project(state) => state,
    };
    // The project channel only registers an existing directory. Reuse the
    // project's normal path, conflict, sandbox and audit checks.
    if request.get("create_child").is_some() {
        return Err(io::Error::other("Choose an existing folder"));
    }
    let response = api_add_project(State(state), HeaderMap::new(), Bytes::from(bytes)).await;
    let status = response.status().as_u16();
    let reply = axum::body::to_bytes(response.into_body(), MAX_FRAME)
        .await
        .map_err(io::Error::other)?;
    answer(pipe, channel, status, &reply).await
}

async fn answer(
    pipe: &mut NamedPipeServer,
    channel: Channel,
    status: u16,
    reply: &[u8],
) -> io::Result<()> {
    pipe.write_u16(status).await?;
    write_frame(pipe, reply, channel.reply_limit()).await?;
    // DisconnectNamedPipe would discard unread response bytes.
    let _ = pipe.read_u8().await;
    Ok(())
}
