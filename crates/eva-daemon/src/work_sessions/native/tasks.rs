//! The task list of a Work session with Eva Native, and its questions to the person. Both are tools
//! of the session itself: the list stays from turn to turn, and a question does not hold up a turn.
use super::super::ledger::Ledger;
use super::super::once::Answered;
use super::super::PendingQuestion;
use super::*;
use eva_harness::{
    format_todo_output, parse_ask_user_batch, AskUserTool, FnQuestionGate, QuestionBatch, TodoItem, Tool, ToolContext, ToolOutput,
    UpdateTodoTool, ASK_USER_NAME, UPDATE_TODO_NAME,
};
use std::sync::Mutex;

pub(super) const PROMPT: &str = "\n\nFor work with more than two steps keep a task list with update_todo from the start: mark the one you work on as in progress, and each one as done when it is. For less work use no list. Do the whole work by yourself. When something needs a decision that only the person can make, ask with ask_user, and go on with what does not depend on the answer.";

/// The two tools. A session of a Work plan has nobody who answers, and its plan has its own list.
pub(super) fn tools(live: &Arc<LiveWorkSession>, ledger: &Arc<Mutex<Ledger>>) -> Vec<Box<dyn Tool>> {
    if live.assignment.is_some() {
        return Vec::new();
    }
    let unused = FnQuestionGate::new(|_| Err(String::new()));
    vec![
        Box::new(Tasks { live: Arc::clone(live), ledger: Arc::clone(ledger), form: UpdateTodoTool::new() }),
        Box::new(Ask { live: Arc::clone(live), form: AskUserTool::new(Arc::new(unused)) }),
    ]
}

struct Tasks {
    live: Arc<LiveWorkSession>,
    ledger: Arc<Mutex<Ledger>>,
    /// The built-in tool, for its texts.
    form: UpdateTodoTool,
}

impl Tool for Tasks {
    fn name(&self) -> &str { UPDATE_TODO_NAME }
    fn description(&self) -> &str { "Create or update the task list of this session, so that progress stays visible." }
    fn compact_description(&self) -> &str { "Create or update the task list." }
    fn parameters_schema(&self) -> Value { self.form.parameters_schema() }
    fn usage_hint(&self) -> Option<&str> { self.form.usage_hint() }
    fn kind(&self) -> ToolKind { ToolKind::ReadOnly }
    fn summarize(&self, args: &Value) -> String { self.form.summarize(args) }

    fn run(&self, args: Value, ctx: &ToolContext<'_>) -> ToolOutput {
        let list = UpdateTodoTool::with_shared_state(Arc::new(Mutex::new(self.live.tasks())));
        let output = list.run(args, ctx);
        if output.is_error {
            return output;
        }
        let evidence = self.ledger.lock().unwrap_or_else(|p| p.into_inner()).evidence.clone();
        let (items, note) = self.live.note_goal(|goal| goal.plan(list.items(), &evidence)).unwrap_or_else(|| (list.items(), None));
        self.live.set_tasks(&items);
        let mut output = format_todo_output(&items);
        if let Some(note) = note {
            output.content.push_str(&format!("\n{note}"));
        }
        output
    }
}

struct Ask {
    live: Arc<LiveWorkSession>,
    form: AskUserTool,
}

impl Tool for Ask {
    fn name(&self) -> &str { ASK_USER_NAME }
    fn description(&self) -> &str {
        "Ask the person something that only they can decide, with choices where possible. The question waits in the session and the answer comes later as a message, so go on with what does not depend on it."
    }
    fn compact_description(&self) -> &str { "Ask the person what only they can decide. The answer comes later as a message." }
    fn parameters_schema(&self) -> Value { self.form.parameters_schema() }
    fn usage_hint(&self) -> Option<&str> { self.form.usage_hint() }
    fn kind(&self) -> ToolKind { ToolKind::ReadOnly }
    fn summarize(&self, args: &Value) -> String { self.form.summarize(args) }

    fn run(&self, args: Value, _ctx: &ToolContext<'_>) -> ToolOutput {
        match parse_ask_user_batch(&args) {
            Ok(batch) => {
                let asked = self.live.ask_once(batch);
                let mut words = Vec::new();
                if !asked.answered.is_empty() {
                    let known: Vec<String> = asked.answered.iter().map(Answered::line).collect();
                    words.push(format!("The person answered this before:\n{}\nWork with that answer. Only when something has changed since, ask again and say in the question what changed.", known.join("\n")));
                }
                if asked.open {
                    words.push("A question about this stands in the session already. Do not ask it again.".into());
                }
                if asked.new {
                    words.push("The question stands in the session now.".into());
                }
                if asked.new || asked.open {
                    words.push("The answer comes later as a message. Go on with everything that does not depend on it. When nothing is left to do without the answer, end this turn with one sentence that says so.".into());
                }
                // The page leaves out the two steps that asked the person nothing (ASKED_BEFORE there).
                let shown = match (asked.new, asked.open) {
                    (true, _) => "Asked you a question",
                    (_, true) => "Your answer to a question is still open",
                    _ => "Looked up your earlier answer",
                };
                ToolOutput::ok(words.join(" "), shown)
            }
            Err(why) => ToolOutput::err(why),
        }
    }
}

/// The card of the session, in the shape that every agent's questions have.
pub(crate) fn question_card(batch: &QuestionBatch) -> PendingQuestion {
    let questions: Vec<Value> = batch.questions.iter().map(|q| {
        let options: Vec<Value> = q.options.iter().map(|option| json!({"label": option.label, "description": option.description})).collect();
        json!({"id": q.id, "question": q.prompt, "header": q.header, "options": options, "multi": q.multi_select})
    }).collect();
    let (text, fields) = crate::omp_rpc::question_text_and_fields(&json!({"method": "ask", "message": batch.intro, "questions": questions}));
    PendingQuestion {
        request_id: format!("ask_{}", Uuid::new_v4().simple()),
        method: "ask".into(),
        title: batch.title.clone(),
        message: batch.intro.clone(),
        questions: Some(json!(questions)),
        text,
        fields,
        created_at: now_iso(),
        ..PendingQuestion::default()
    }
}

impl LiveWorkSession {
    /// The task list as the agent last wrote it.
    fn tasks(&self) -> Vec<TodoItem> {
        let todos = self.inner.lock().unwrap_or_else(|p| p.into_inner()).todos.clone();
        serde_json::from_value(json!(todos)).unwrap_or_default()
    }

    fn set_tasks(&self, items: &[TodoItem]) {
        let list: Vec<Value> = items.iter().map(|item| json!(item)).collect();
        {
            let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            inner.todos.clone_from(&list);
            inner.going.planned = true;
        }
        self.append_event("todo_update", json!({ "items": list }));
    }
}
