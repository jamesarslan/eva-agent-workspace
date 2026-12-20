//! Catalog progress disappears when its worker exits. Keep a final result per
//! model so the UI can distinguish a finished download, a cancel and an error.
use eva_catalog::{CancelToken, DownloadError};
use eva_local::LocalError;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Mutex;

#[derive(Debug)]
struct Job {
    cancel: Option<CancelToken>,
    status: Value,
}

#[derive(Default, Debug)]
pub(super) struct Downloads(Mutex<HashMap<String, Job>>);

impl Downloads {
    pub fn begin(&self, id: &str) -> Result<CancelToken, LocalError> {
        let mut jobs = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if jobs.get(id).is_some_and(|job| job.cancel.is_some()) {
            return Err(LocalError::Conflict("This model is already downloading.".into()));
        }
        let cancel = CancelToken::new();
        jobs.insert(id.to_owned(), Job {
            cancel: Some(cancel.clone()),
            status: json!({"id": id, "phase":"queued"}),
        });
        Ok(cancel)
    }

    pub fn finish(&self, id: &str, error: Option<DownloadError>) {
        let mut jobs = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(job) = jobs.get_mut(id) {
            job.status = match error {
                None => json!({"id": id, "phase":"done"}),
                Some(DownloadError::Cancelled) => json!({"id": id, "phase":"cancelled"}),
                Some(e) => json!({"id": id, "phase":"failed", "message":e.to_string()}),
            };
            job.cancel = None;
        }
    }

    pub fn cancel(&self, id: &str) -> bool {
        let jobs = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(token) = jobs.get(id).and_then(|job| job.cancel.as_ref()) {
            token.cancel();
            return true;
        }
        eva_catalog::cancel_download(id)
    }

    pub fn remove(&self, id: &str) -> Result<(), LocalError> {
        let mut jobs = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if jobs.get(id).is_some_and(|job| job.cancel.is_some()) {
            return Err(LocalError::Conflict("Cancel the download before removing this model.".into()));
        }
        jobs.remove(id);
        Ok(())
    }

    pub fn report(&self) -> Value {
        let jobs = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let mut states: HashMap<_, _> = jobs.iter()
            .map(|(id, job)| (id.clone(), job.status.clone())).collect();
        for job in eva_catalog::jobs().into_values() {
            // A final progress event precedes the worker's return and cache refresh.
            if job.phase != eva_catalog::DownloadPhase::Done {
                states.insert(job.id.clone(), json!(job));
            }
        }
        json!({"jobs":states})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn download_state_survives_completion_and_allows_retry() {
        let jobs = Downloads::default();
        let token = jobs.begin("demo").unwrap();
        assert_eq!(jobs.report()["jobs"]["demo"]["phase"], "queued");
        assert!(jobs.begin("demo").is_err());
        assert!(jobs.remove("demo").is_err());
        assert!(jobs.cancel("demo") && token.is_cancelled());
        jobs.finish("demo", Some(DownloadError::Cancelled));
        assert_eq!(jobs.report()["jobs"]["demo"]["phase"], "cancelled");
        jobs.begin("demo").unwrap();
        jobs.finish("demo", Some(DownloadError::HubFailure { message: "Download failed.".into() }));
        assert_eq!(jobs.report()["jobs"]["demo"]["phase"], "failed");
        jobs.begin("demo").unwrap();
        jobs.finish("demo", None);
        assert_eq!(jobs.report()["jobs"]["demo"]["phase"], "done");
        jobs.remove("demo").unwrap();
        assert_eq!(jobs.report()["jobs"]["demo"], Value::Null);
    }
}
