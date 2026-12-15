//! Owner actions for Eva-created drafts in the local CLI template directory.

use super::{err, get_template, owner, TemplatesState};
use axum::extract::{rejection::JsonRejection, Path as AxumPath, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use eva_templates::{
    personal::{personal_toml, TemplateDraft},
    user_templates_dir, LoadedTemplate, Template, TemplateSource,
};
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::sync::Mutex;

static WRITES: Mutex<()> = Mutex::new(());

pub(super) fn revision(t: &Template) -> String {
    let bytes = serde_json::to_vec(t).expect("serializable template");
    format!("{:x}", Sha256::digest(bytes))
}

pub(super) fn conflict() -> Response {
    err(
        StatusCode::CONFLICT,
        "template_changed",
        "This template changed. Reopen it before making another change.",
    )
}

fn invalid(message: &str) -> Response {
    err(StatusCode::BAD_REQUEST, "invalid_request", message)
}

pub(super) fn private_text() -> Response {
    invalid("Remove secrets and protected placeholders from the template and its answers.")
}

fn storage_error() -> Response {
    err(
        StatusCode::CONFLICT,
        "template_storage",
        "Eva could not change this template. Check the local templates folder and try again.",
    )
}

fn managed_id(id: &str) -> bool {
    id.strip_prefix("my-")
        .is_some_and(|tail| tail.len() == 16 && tail.bytes().all(|c| c.is_ascii_hexdigit()))
}

fn ordinary(path: &Path, directory: bool) -> bool {
    let Ok(meta) = path.symlink_metadata() else {
        return false;
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Also refuse directory junctions.
        if meta.file_attributes() & 0x400 != 0 {
            return false;
        }
    }
    if directory {
        meta.is_dir()
    } else {
        meta.is_file() && meta.len() <= 48 * 1024
    }
}

trait PersonalFiles {
    fn lookup(&self, id: &str) -> Option<LoadedTemplate>;
    fn editable(&self, loaded: &LoadedTemplate) -> bool;
    fn change(&self, id: &str, prior: Option<&LoadedTemplate>, raw: Option<&str>)
        -> io::Result<()>;
}

pub(super) struct Local<'a>(pub(super) &'a Path);

impl PersonalFiles for Local<'_> {
    fn lookup(&self, id: &str) -> Option<LoadedTemplate> {
        get_template(Some(self.0), id)
    }

    fn editable(&self, loaded: &LoadedTemplate) -> bool {
        let id = &loaded.template.id;
        if !managed_id(id) || loaded.source != TemplateSource::User {
            return false;
        }
        let dir = user_templates_dir(self.0);
        let path = dir.join(format!("{id}.toml"));
        loaded.path.as_ref() == Some(&path)
            && ordinary(&dir, true)
            && ordinary(&path, false)
            && personal_toml(&loaded.template)
                .is_ok_and(|bytes| fs::read(&path).is_ok_and(|raw| raw == bytes.as_bytes()))
    }

    fn change(
        &self,
        id: &str,
        prior: Option<&LoadedTemplate>,
        raw: Option<&str>,
    ) -> io::Result<()> {
        let dir = user_templates_dir(self.0);
        if prior.is_none() && !dir.try_exists()? {
            let mut builder = fs::DirBuilder::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            builder.create(&dir)?;
        }
        if !managed_id(id) || !ordinary(&dir, true) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let path = dir.join(format!("{id}.toml"));
        let Some(text) = raw else {
            if prior.is_none_or(|t| !self.editable(t)) {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            return fs::remove_file(path);
        };
        let mut next = tempfile::NamedTempFile::new_in(&dir)?;
        next.write_all(text.as_bytes())?;
        next.as_file().sync_all()?;
        if let Some(t) = prior {
            if !self.editable(t) {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            next.persist(&path)?;
        } else {
            next.persist_noclobber(&path)?;
        }
        Ok(())
    }
}

pub(super) fn editable(home: &Path, item: &LoadedTemplate) -> bool {
    Local(home).editable(item)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RemoveRequest {
    revision: String,
}

enum Change {
    Save(TemplateDraft),
    Delete(RemoveRequest),
}

fn apply(
    st: &TemplatesState,
    store: &dyn PersonalFiles,
    id: Option<String>,
    change: Change,
) -> Response {
    let (source, expected) = match &change {
        Change::Save(draft) => {
            if id.is_some() && draft.copy_from.is_some() {
                return invalid("Choose either a copy or an edit.");
            }
            (
                id.as_ref().or(draft.copy_from.as_ref()),
                draft.revision.as_ref(),
            )
        }
        Change::Delete(req) => (id.as_ref(), Some(&req.revision)),
    };
    let original = match source {
        Some(key) => {
            let Some(found) = store.lookup(key) else {
                return err(
                    StatusCode::NOT_FOUND,
                    "not_found",
                    "This template is no longer available.",
                );
            };
            if expected != Some(&revision(&found.template)) {
                return conflict();
            }
            if id.is_some() && !store.editable(&found) {
                return err(
                    StatusCode::CONFLICT,
                    "read_only",
                    "Make a copy to edit this template in Eva.",
                );
            }
            Some(found)
        }
        None if expected.is_some() => return conflict(),
        None => None,
    };
    let prior = id.as_ref().and(original.as_ref());
    let id =
        id.unwrap_or_else(|| format!("my-{}", &uuid::Uuid::new_v4().simple().to_string()[..16]));
    let Change::Save(draft) = change else {
        return match store.change(&id, prior, None) {
            Ok(()) => Json(json!({"ok":true,"id":id})).into_response(),
            Err(_) => storage_error(),
        };
    };
    let prepared = draft.prepare(&id, original.as_ref().map(|t| &t.template));
    let Ok(template) = prepared else {
        return invalid(prepared.unwrap_err());
    };
    let Ok(raw) = personal_toml(&template) else {
        return storage_error();
    };
    let private = |value: &str| st.vault.unsafe_for_memory(value);
    if private(&template.title)
        || private(&template.description)
        || private(&template.words)
        || template
            .blanks
            .iter()
            .any(|b| private(&b.question) || b.default.as_deref().is_some_and(private))
        || private(&raw)
    {
        return private_text();
    }
    match store.change(&id, prior, Some(&raw)) {
        Ok(()) => Json(json!({"id":id,"revision":revision(&template)})).into_response(),
        Err(_) => storage_error(),
    }
}

async fn mutate(
    st: TemplatesState,
    headers: HeaderMap,
    id: Option<String>,
    body: Result<Change, JsonRejection>,
) -> Response {
    if let Err(r) = owner(&st.cfg, &headers) {
        return r;
    }
    let Ok(change) = body else {
        return invalid("Check the fields and try again.");
    };
    tokio::task::spawn_blocking(move || {
        let Ok(_lock) = WRITES.lock() else {
            return storage_error();
        };
        apply(&st, &Local(&st.resolve_eva_home()), id, change)
    })
    .await
    .unwrap_or_else(|_| storage_error())
}

pub(super) async fn create(
    State(st): State<TemplatesState>,
    headers: HeaderMap,
    body: Result<Json<TemplateDraft>, JsonRejection>,
) -> Response {
    mutate(
        st,
        headers,
        None,
        body.map(|Json(draft)| Change::Save(draft)),
    )
    .await
}

pub(super) async fn edit(
    State(st): State<TemplatesState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    body: Result<Json<TemplateDraft>, JsonRejection>,
) -> Response {
    mutate(
        st,
        headers,
        Some(id),
        body.map(|Json(draft)| Change::Save(draft)),
    )
    .await
}

pub(super) async fn delete(
    State(st): State<TemplatesState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    body: Result<Json<RemoveRequest>, JsonRejection>,
) -> Response {
    mutate(
        st,
        headers,
        Some(id),
        body.map(|Json(req)| Change::Delete(req)),
    )
    .await
}
