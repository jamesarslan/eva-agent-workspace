//! Explicit one-shot lists for a local Autonomous factory. Only the current daemon owns the
//! unstarted tasks. Losing the web client does not cancel a list or submit it again.
use super::*;
use axum::extract::{rejection::JsonRejection, RawQuery};
use chrono::DateTime;
use eva_factory::{clean_canonical_path, RunStatus};
use policy::{Review, Snapshot};
use receipt::Receipt;
use serde_json::Value;
use uuid::Uuid;

mod policy;
mod receipt;
#[cfg(test)]
mod tests;

const MAX_TASKS: usize = 10;
const MAX_TASK_CHARS: usize = 4000;
const BUSY: &str =
    "Another list or task is active in this folder. Check it before starting a new list.";
const STOP: &str = "Stopped at your request. No further tasks will start.";
const RUNNING: &str = "Running the reviewed tasks in order.";

fn digest(value: &impl Serialize) -> String {
    eva_factory::store::sha256_hex(&serde_json::to_vec(value).expect("serializable review fields"))
}

// Keep a compact profile label, never a command, free-form output or a protected value.
fn worker_label(st: &FactoriesState, profile: &str) -> Option<String> {
    if profile.len() > 128
        || profile.starts_with('-')
        || profile
            .split(['/', ':'])
            .any(|s| matches!(s, "" | "." | ".."))
        || !profile
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':' | '/'))
    {
        return None;
    }
    let value = profile.to_owned();
    validate_saved_text(st, [&value]).ok().map(|_| value)
}

#[derive(Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Status {
    Running,
    Stopping,
    Stopped,
    Completed,
    Blocked,
    Failed,
}

#[derive(Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
enum TaskStatus {
    Pending,
    Running,
    Completed,
    Blocked,
    Failed,
    Skipped,
}

#[derive(Serialize)]
struct Task {
    task: String,
    status: TaskStatus,
    message: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    run_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    worker: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    request: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    started_at: Option<DateTime<Utc>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    finished_at: Option<DateTime<Utc>>,
}

#[derive(Serialize)]
struct Batch {
    id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    worker: Option<String>,
    status: Status,
    started_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    message: &'static str,
    tasks: Vec<Task>,
    #[serde(skip)]
    folder: PathBuf,
}

impl Batch {
    fn new(folder: PathBuf, worker: Option<String>, tasks: Vec<String>) -> Self {
        let now = Utc::now();
        Self {
            id: Uuid::new_v4().simple().to_string(),
            worker,
            status: Status::Running,
            started_at: now,
            updated_at: now,
            message: RUNNING,
            folder,
            tasks: tasks
                .into_iter()
                .map(|task| Task {
                    task,
                    status: TaskStatus::Pending,
                    message: "",
                    run_id: None,
                    worker: None,
                    request: None,
                    started_at: None,
                    finished_at: None,
                })
                .collect(),
        }
    }

    fn active(&self) -> bool {
        matches!(self.status, Status::Running | Status::Stopping)
    }

    fn current(&self) -> Option<usize> {
        self.tasks
            .iter()
            .position(|t| t.status == TaskStatus::Running)
    }

    fn finish(&mut self, status: Status, message: &'static str) {
        self.updated_at = Utc::now();
        self.status = status;
        self.message = message;
        for t in &mut self.tasks {
            if t.status == TaskStatus::Pending {
                t.status = TaskStatus::Skipped;
                t.message = "Not started.";
            }
        }
    }

    fn stop(&mut self) {
        if self.current().is_some() {
            self.status = Status::Stopping;
            self.message = "Stopping after the current task.";
            self.updated_at = Utc::now();
        } else if self.active() {
            self.finish(Status::Stopped, STOP);
        }
    }

    fn record(&mut self, index: usize, mut result: Receipt) {
        if result.run_id.is_some() && self.tasks.iter().any(|t| t.run_id == result.run_id) {
            result = Receipt::blocked(receipt::MISSING);
        }
        // A failed command can have no registered run. Never guess its ID or
        // forward process output. Use only the profile the owner reviewed.
        if result.status == TaskStatus::Failed
            && result.run_id.is_none()
            && self
                .worker
                .as_deref()
                .is_some_and(|p| p.starts_with("omp-preset:"))
        {
            result.message = "Workbench failed. Check Runs for activity and verify your OMP preset and account before retrying.";
        }
        let now = Utc::now();
        let task = &mut self.tasks[index];
        task.status = result.status;
        task.message = result.message;
        task.run_id = result.run_id;
        task.worker = result.worker;
        task.request = result.request;
        task.finished_at = Some(now);
        self.updated_at = now;
        match result.status {
            TaskStatus::Failed => self.finish(Status::Failed, result.message),
            TaskStatus::Completed if index + 1 == self.tasks.len() => self.finish(
                Status::Completed,
                "All tasks finished with verified checks.",
            ),
            TaskStatus::Completed if self.status == Status::Stopping => {
                self.finish(Status::Stopped, STOP)
            }
            TaskStatus::Completed => {}
            _ => self.finish(Status::Blocked, result.message),
        }
    }
}

#[derive(Default)]
struct Slots {
    lists: HashMap<String, Batch>,
    singles: Vec<(String, PathBuf)>,
}

impl Slots {
    fn active(&self, name: &str, folder: &Path) -> bool {
        self.lists
            .iter()
            .any(|(key, b)| b.active() && (key == name || b.folder == folder))
    }

    fn ready(&self, snapshot: &Snapshot, count: usize) -> Result<(), &'static str> {
        let review = snapshot.review.as_ref().map_err(|e| *e)?;
        let name = &review.recipe.name;
        if self.active(name, &review.folder)
            || self
                .singles
                .iter()
                .any(|(key, folder)| key == name || folder == &review.folder)
        {
            return Err(BUSY);
        }
        review.ready(count)
    }
}

#[derive(Clone)]
pub(crate) struct Batches {
    epoch: String,
    slots: Arc<Mutex<Slots>>,
}

impl Default for Batches {
    fn default() -> Self {
        Self {
            epoch: Uuid::new_v4().to_string(),
            slots: Arc::default(),
        }
    }
}

pub(super) struct SingleGuard(Batches, (String, PathBuf));

impl Drop for SingleGuard {
    fn drop(&mut self) {
        let mut book = self.0.lock();
        if let Some(i) = book.singles.iter().position(|slot| slot == &self.1) {
            book.singles.swap_remove(i);
        }
    }
}

impl Batches {
    fn lock(&self) -> std::sync::MutexGuard<'_, Slots> {
        self.slots.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Keep a normal web run from racing a list. Existing normal concurrency limits still apply.
    pub(super) fn single(&self, recipe: &FactoryRecipe) -> Option<SingleGuard> {
        let folder = clean_canonical_path(Path::new(&recipe.folder));
        let mut book = self.lock();
        if book.active(&recipe.name, &folder) {
            return None;
        }
        let slot = (recipe.name.clone(), folder);
        book.singles.push(slot.clone());
        Some(SingleGuard(self.clone(), slot))
    }

    /// One exact project only. This is intentionally a projection, never a task,
    /// worker name, path, receipt or text from a running agent.
    pub(crate) fn project_progress(&self, folder: &Path) -> String {
        let book = self.lock();
        let Some(list) = book
            .lists
            .values()
            .filter(|b| b.folder == folder)
            .max_by_key(|b| (b.active(), b.updated_at))
        else {
            return "No list since Eva started".to_owned();
        };
        let status = match list.status {
            Status::Running => "Running",
            Status::Stopping => "Stopping",
            Status::Stopped => "Stopped",
            Status::Completed => "Complete",
            Status::Blocked => "Blocked",
            Status::Failed => "Failed",
        };
        let done = list
            .tasks
            .iter()
            .filter(|t| t.status == TaskStatus::Completed)
            .count();
        format!("{status} · {done} of {} verified", list.tasks.len())
    }

    pub(super) fn summary(&self, recipe: &FactoryRecipe) -> Option<Value> {
        // Avoid probing every saved folder, including detached drives, on a normal list read.
        if !self.lock().lists.contains_key(&recipe.name) {
            return None;
        }
        let folder = clean_canonical_path(Path::new(&recipe.folder));
        let book = self.lock();
        let b = book
            .lists
            .get(&recipe.name)
            .filter(|b| b.folder == folder)?;
        Some(json!({
            "id": b.id, "status": b.status, "current": b.current().map_or(0, |i| i + 1),
            "completed": b.tasks.iter().filter(|t| t.status == TaskStatus::Completed).count(),
            "total": b.tasks.len(),
        }))
    }

    pub(super) fn active(&self, name: &str) -> bool {
        self.lock().lists.get(name).is_some_and(Batch::active)
    }

    fn revision(&self, book: &Slots, name: &str, snapshot: &Snapshot) -> String {
        let previous = book.lists.get(name).map(|b| (&b.id, b.status));
        digest(&(
            &self.epoch,
            name,
            &snapshot.recipe_revision,
            &snapshot.binding,
            previous,
        ))
    }

    fn view(&self, book: &Slots, name: &str, snapshot: &Snapshot) -> Value {
        let reason = book.ready(snapshot, 2).err().unwrap_or_default();
        let review = snapshot.review.as_ref().ok();
        let recipe = review.map(|r| &r.recipe);
        let batch = book
            .lists
            .get(name)
            .filter(|b| b.active() || snapshot.target.as_ref().is_none_or(|r| *r == b.folder));
        json!({
            "name": name, "recipe_revision": snapshot.recipe_revision,
            "work_level": snapshot.work_level.as_str(),
            "batch_revision": self.revision(book, name, snapshot),
            "can_start": reason.is_empty(), "reason": reason, "batch": batch,
            "max_tasks": MAX_TASKS, "max_task_chars": MAX_TASK_CHARS,
            "remaining_today": review.map(Review::remaining),
            "worker": recipe.map(|r| &r.worker), "folder": recipe.map(|r| &r.folder),
            "deliver": recipe.map(|r| &r.deliver), "limits": recipe.map(|r| &r.limits),
        })
    }

    /// Only this exact dispatch can update the current list, including during stop/restart races.
    fn update<T>(&self, name: &str, id: &str, f: impl FnOnce(&mut Batch) -> T) -> Option<T> {
        let mut book = self.lock();
        let batch = book
            .lists
            .get_mut(name)
            .filter(|b| b.id == id && b.active())?;
        Some(f(batch))
    }
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Action {
    Start {
        confirm: bool,
        expected_recipe_revision: String,
        expected_batch_revision: String,
        tasks: Vec<String>,
    },
    Stop {
        id: String,
    },
}

fn validate(st: &FactoriesState, tasks: &mut [String]) -> Result<(), Response> {
    if !(2..=MAX_TASKS).contains(&tasks.len()) {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "task_count",
            "Review between 2 and 10 tasks.",
        ));
    }
    for i in 0..tasks.len() {
        let task = tasks[i].trim();
        if task.is_empty()
            || task.starts_with('-')
            || task.chars().count() > MAX_TASK_CHARS
            || task
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\t' | '\r' | '\n'))
            || tasks[..i].iter().any(|t| t == task)
        {
            return Err(err(StatusCode::BAD_REQUEST, "invalid_task",
                "Use distinct tasks of 1 to 4,000 characters, without a leading hyphen or control characters."));
        }
        tasks[i] = task.to_owned();
    }
    validate_saved_text(st, tasks.iter())
}

pub(super) async fn read(
    State(st): State<FactoriesState>,
    headers: HeaderMap,
    AxumPath(name): AxumPath<String>,
    RawQuery(query): RawQuery,
) -> Response {
    if let Err(e) = owner(&st.cfg, &headers) {
        return e;
    }
    dispatch(st, name, query, None).await
}

pub(super) async fn change(
    State(st): State<FactoriesState>,
    headers: HeaderMap,
    AxumPath(name): AxumPath<String>,
    RawQuery(query): RawQuery,
    body: Result<Json<Action>, JsonRejection>,
) -> Response {
    if let Err(e) = owner(&st.cfg, &headers) {
        return e;
    }
    let Ok(Json(action)) = body else {
        return err(
            StatusCode::BAD_REQUEST,
            "invalid_batch",
            "Send one complete start or stop action.",
        );
    };
    dispatch(st, name, query, Some(action)).await
}

async fn dispatch(
    st: FactoriesState,
    name: String,
    query: Option<String>,
    action: Option<Action>,
) -> Response {
    if query.is_some() || validate_factory_name(&name).is_err() {
        return err(
            StatusCode::BAD_REQUEST,
            "invalid_target",
            "Choose a local factory by name.",
        );
    }
    let mut response = tokio::task::spawn_blocking(move || handle(st, name, action))
        .await
        .unwrap_or_else(|_| {
            err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "batch_error",
                "The list could not be checked. Refresh its status before trying again.",
            )
        });
    response.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        "no-store".parse().unwrap(),
    );
    response
}

fn handle(st: FactoriesState, name: String, action: Option<Action>) -> Response {
    let batches = &st.batches;
    if let Some(Action::Stop { id }) = &action {
        // Stop stays available even if a policy, recipe or folder disappeared during a run.
        let mut book = batches.lock();
        let Some(b) = book.lists.get_mut(&name).filter(|b| b.id == *id) else {
            return err(
                StatusCode::CONFLICT,
                "batch_changed",
                "Check the current list before stopping it.",
            );
        };
        b.stop();
    }
    let snapshot = Snapshot::load(&st, &name);
    let Some(Action::Start {
        confirm,
        expected_recipe_revision,
        expected_batch_revision,
        mut tasks,
    }) = action
    else {
        let book = batches.lock();
        if snapshot.recipe_revision.is_empty() && !book.lists.contains_key(&name) {
            return err(
                StatusCode::NOT_FOUND,
                "not_found",
                "This factory could not be opened.",
            );
        }
        return Json(batches.view(&book, &name, &snapshot)).into_response();
    };
    if !confirm {
        return err(
            StatusCode::BAD_REQUEST,
            "not_confirmed",
            "Review and confirm this exact list before starting.",
        );
    }
    if let Err(e) = validate(&st, &mut tasks) {
        return e;
    }
    let worker = snapshot
        .review
        .as_ref()
        .ok()
        .and_then(|r| worker_label(&st, &r.recipe.worker));
    let mut book = batches.lock();
    if expected_recipe_revision != snapshot.recipe_revision
        || expected_batch_revision != batches.revision(&book, &name, &snapshot)
    {
        return err(
            StatusCode::CONFLICT,
            "batch_changed",
            "The factory or list changed. Refresh and review it again.",
        );
    }
    if let Err(reason) = book.ready(&snapshot, tasks.len()) {
        return err(StatusCode::CONFLICT, "batch_blocked", reason);
    }
    let list = Batch::new(
        snapshot.review.as_ref().unwrap().folder.clone(),
        worker,
        tasks,
    );
    let id = list.id.clone();
    book.lists.insert(name.clone(), list);
    let accepted = batches.view(&book, &name, &snapshot);
    drop(book);
    // Launch from this same blocking operation. A lost HTTP client cannot strand a claimed list.
    tokio::task::spawn_blocking(move || run(st, snapshot.review.unwrap(), id));
    (StatusCode::ACCEPTED, Json(accepted)).into_response()
}

// Do not leave a list in "running" state if the worker itself fails unexpectedly.
struct Interrupted<'a>(&'a Batches, &'a str, &'a str);
impl Drop for Interrupted<'_> {
    fn drop(&mut self) {
        self.0.update(self.1, self.2, |b| {
            if let Some(i) = b.current() {
                b.record(i, Receipt::failed());
            } else {
                b.finish(
                    Status::Failed,
                    "The list was interrupted. Check the last run before retrying.",
                );
            }
        });
    }
}

fn run(st: FactoriesState, mut review: Review, id: String) {
    let name = review.recipe.name.clone();
    let _guard = Interrupted(&st.batches, &name, &id);
    let mut previous: Option<receipt::Verified> = None;
    for index in 0..MAX_TASKS {
        let Some((task, count)) = st.batches.update(&name, &id, |b| {
            (b.tasks[index].task.clone(), b.tasks.len() - index)
        }) else {
            break;
        };
        let plan = (|| {
            if validate_saved_text(&st, [&task]).is_err() {
                return Err("This task now contains protected text.");
            }
            review.fresh(&st, None)?;
            review.ready(count)?;
            let args = review.command(&st, &task)?;
            if let Some(record) = &previous {
                record.recheck(&st)?;
            }
            review.fresh(&st, None)?;
            Ok(args)
        })();
        let args = match plan {
            Ok(args) => args,
            Err(reason) => {
                st.batches
                    .update(&name, &id, |b| b.record(index, Receipt::blocked(reason)));
                break;
            }
        };
        let Some(started) = st.batches.update(&name, &id, |b| {
            let now = Utc::now();
            let t = &mut b.tasks[index];
            t.status = TaskStatus::Running;
            t.started_at = Some(now);
            b.updated_at = now;
            now
        }) else {
            break;
        };
        let mut result = launch(&st, &mut review, &task, &args, started);
        previous = result.verified.take();
        st.batches.update(&name, &id, |b| b.record(index, result));
    }
}

fn launch(
    st: &FactoriesState,
    review: &mut Review,
    task: &str,
    args: &[String],
    started: DateTime<Utc>,
) -> Receipt {
    let store = FactoryStore::new(&st.resolve_eva_home());
    let mut refused = None;
    let output = store.run_checked(&review.recipe, task, WorkLevel::Turbo, false, || {
        // The shared run ledger has now reserved a slot atomically. Check the trust and
        // exact history again before the only call which can start a worker.
        if let Err(reason) = review.fresh(st, Some((task, RunStatus::Running))) {
            refused = Some(reason);
            return Err(FactoryError::new(reason));
        }
        st.host.run_wb(&st.wb_bin(), args)
    });
    let output = match output {
        Ok(Some(o)) => o,
        Err(RunError::Failed(_)) if refused.is_none() => return Receipt::failed(),
        _ => return Receipt::blocked(refused.unwrap_or(policy::CHANGED)),
    };
    let mut result = receipt::check(st, &review.recipe, task, started, &output);
    if result.status == TaskStatus::Completed {
        match review.fresh(st, Some((task, RunStatus::Finished))) {
            Ok(ledger) => review.ledger = ledger,
            Err(reason) => {
                result.status = TaskStatus::Blocked;
                result.message = reason;
            }
        }
    }
    result
}
