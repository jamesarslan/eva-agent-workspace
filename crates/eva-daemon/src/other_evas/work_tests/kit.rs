//! A second Eva with a scripted model, a home folder of its own and one project, for the tests of
//! work on another computer.
use crate::other_evas::test_kit::*;
use crate::other_evas::*;
use crate::harness_chat::tests::spawn_scripted_openai;
use crate::work_sessions::WorkSessionManager;
use eva_approvals::{decide, Mode, Verdict};
use eva_machines::other_eva::work::{Done, News, No as NoWork, Started, State, Work};
use here::Here;

pub(in crate::other_evas) struct There {
    _dir: tempfile::TempDir,
    pub st: AppState,
    pub home: PathBuf,
    /// The project `demo-repo`.
    pub project: String,
    /// What its model was asked.
    pub asked: Arc<Mutex<Vec<Value>>>,
}

/// Its model gives these replies one after another.
pub(in crate::other_evas) fn there(replies: Vec<String>) -> There {
    let dir = tempfile::tempdir().unwrap();
    let (url, asked) = spawn_scripted_openai(replies);
    let mut st = crate::tests::offline_state(&dir.path().join("eva"));
    let lanes = format!("[[lanes]]\nid = \"desk\"\nkind = \"openai\"\nbase_url = \"{url}\"\nmodel = \"demo-model\"\n");
    st.cfg = Arc::new(toml::from_str(&lanes).unwrap());
    st.work_sessions = Some(Arc::new(WorkSessionManager::new(Arc::clone(&st.cfg), st.db.clone())));
    eva_worklevel::set(&st.db.data_dir(), eva_worklevel::WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
    st.db.computers.sessions_are(&st.cfg, st.work_sessions.as_ref().unwrap());
    let home = crate::projects::canonicalize_clean(dir.path()).unwrap().join("home");
    std::fs::create_dir_all(home.join("demo-repo")).unwrap();
    st.db.computers.here.home_is(home.clone());
    let added = crate::projects::add_project(&st.db, &home.join("demo-repo"), None).unwrap();
    let (crate::projects::AddOutcome::Added(project) | crate::projects::AddOutcome::AlreadyAdded(project)) = added;
    There { _dir: dir, st, home, project: project.id, asked }
}

pub(in crate::other_evas) fn ticket(n: u8) -> String {
    format!("{n:032x}")
}

impl There {
    pub fn sessions(&self) -> &Arc<WorkSessionManager> {
        self.st.work_sessions.as_ref().unwrap()
    }

    /// As the `eva` command of another Eva asks.
    pub async fn work(&self, ask: Work) -> Result<Done, NoWork> {
        self.work_as(answer::ACTOR, ask).await
    }

    /// The same from an Eva whose owner said yes to free work here.
    pub async fn work_freely(&self, ask: Work) -> Result<Done, NoWork> {
        Here::of(&self.st, true).unwrap().work(answer::ACTOR.into(), ask).await
    }

    pub async fn work_as(&self, actor: &str, ask: Work) -> Result<Done, NoWork> {
        assert!(ask.ok(), "{ask:?}");
        Here::of(&self.st, false).unwrap().work(actor.into(), ask).await
    }

    pub fn start(&self, n: u8, prompt: &str) -> Work {
        Work::SessionStart {
            model: None,
            ticket: ticket(n),
            harness: "eva".into(),
            preset: None,
            project: Some(self.project.clone()),
            folder: None,
            prompt: prompt.into(),
        }
    }

    pub async fn started(&self, n: u8, prompt: &str) -> Started {
        match self.work(self.start(n, prompt)).await.unwrap() {
            Done::Started(started) => started,
            other => panic!("{other:?}"),
        }
    }

    pub async fn read(&self, id: &str, after: u64, wait: u32) -> News {
        match self.work(Work::SessionRead { id: id.into(), after, wait }).await.unwrap() {
            Done::News(news) => news,
            other => panic!("{other:?}"),
        }
    }

    /// Read on until the agent is done or somebody has to answer, as the page does.
    pub async fn read_to_the_end(&self, from: &Started) -> News {
        let mut news = self.read(&from.session, from.number, 20).await;
        while matches!(news.state, State::Starting | State::Running) || news.more {
            let more = self.read(&from.session, news.number, 20).await;
            assert!(more.number > news.number || more.state != news.state, "nothing new in 20 seconds: {more:?}");
            news = News { events: [news.events, more.events].concat(), ..more };
        }
        news
    }

    /// The way to this Eva from another one, without SSH.
    pub fn way(&self) -> Arc<Way> {
        let beside = Beside { st: self.st.clone(), runtime: tokio::runtime::Handle::current(), requests: Mutex::default() };
        Arc::new(Way { beside, breaks: Mutex::default(), off: Default::default() })
    }
}

/// A connection that can break after a request arrived.
pub(in crate::other_evas) struct Way {
    pub beside: Beside,
    /// How many of the next answers get lost, for each verb.
    pub breaks: Mutex<HashMap<&'static str, usize>>,
    /// That computer is not there. A request is written down and does not arrive.
    pub off: std::sync::atomic::AtomicBool,
}

impl Way {
    /// The requests with this verb. Every one that is about work says that this Eva reads the
    /// answers of today.
    pub fn sent(&self, verb: &str) -> Vec<Value> {
        let all = self.beside.requests.lock().unwrap();
        let mut sent: Vec<Value> = all.iter().map(|text| serde_json::from_str(text).unwrap()).filter(|ask: &Value| ask["do"] == verb).collect();
        for ask in &mut sent {
            let says = ask.as_object_mut().unwrap().remove("whole");
            assert_eq!(says, (verb != "ask_again").then_some(json!(true)), "{ask}");
        }
        sent
    }
}

impl Link for Way {
    fn overview(&self, target: &str) -> Result<Overview, Problem> {
        self.beside.overview(target)
    }

    fn request(&self, target: &str, body: &Value) -> Result<Value, Problem> {
        if self.off.load(std::sync::atomic::Ordering::SeqCst) {
            self.beside.requests.lock().unwrap().push(body.to_string());
            return Err(Problem::NotReachable);
        }
        let answer = self.beside.request(target, body);
        let mut breaks = self.breaks.lock().unwrap();
        match breaks.get_mut(body["do"].as_str().unwrap_or_default()).filter(|left| **left > 0) {
            Some(left) => {
                *left -= 1;
                Err(Problem::NotReachable)
            }
            None => answer,
        }
    }
}

/// The Eva of the person, who asks in a chat. It knows the other computer as `gpu-box`.
pub(in crate::other_evas) struct Chat {
    _dir: tempfile::TempDir,
    pub st: AppState,
    pub thread: String,
    /// The questions to the person, and what they say to each.
    pub asked: Arc<Mutex<Vec<(eva_harness::ApprovalRequest, eva_approvals::Step)>>>,
    pub says_yes: Arc<std::sync::atomic::AtomicBool>,
    /// The mode of the chat. "Allow everything", so that only the other computer asks.
    pub mode: Arc<Mutex<Mode>>,
}

pub(in crate::other_evas) fn chat(link: Arc<dyn Link>) -> Chat {
    let (dir, st) = eva();
    connect(&st, link);
    machines(&st.db.data_dir()).set_eva_seen(BOX, true).unwrap();
    let thread = st.db.create_thread_in_project("eva", "Plans", None).unwrap().id;
    let mode = Arc::new(Mutex::new(Mode::Everything(Default::default())));
    Chat { _dir: dir, st, thread, asked: Arc::default(), says_yes: Arc::default(), mode }
}

impl Chat {
    pub fn origin(&self) -> tools::Origin {
        tools::Origin::Chat { agent: "eva".into(), thread: self.thread.clone() }
    }

    pub fn offer(&self, access: crate::agent_spaces::OtherComputers, origin: tools::Origin) -> Vec<Box<dyn eva_harness::Tool>> {
        tools::offer(self.place(access, origin))
    }

    /// As a chat gets them, which may have no project.
    pub fn offer_in_chat(&self, only_reads: bool) -> Vec<Box<dyn eva_harness::Tool>> {
        tools::offer_in_chat(self.place(crate::agent_spaces::OtherComputers::Work, self.origin()), Arc::new(only_reads.into()))
    }

    fn place(&self, access: crate::agent_spaces::OtherComputers, origin: tools::Origin) -> tools::Place {
        let (asked, says_yes) = (Arc::clone(&self.asked), Arc::clone(&self.says_yes));
        let (mode, db) = (Arc::clone(&self.mode), self.st.db.clone());
        // As a chat and a Work session decide it.
        let goes_on: tools::GoesOn = Arc::new(move |request, step| {
            let free = free::for_step(&db, &request.tool_name, &request.arguments).map(Mode::Everything);
            [Some(*mode.lock().unwrap()), free].into_iter().flatten().any(|mode| decide(mode, step) == Verdict::Run)
        });
        let runs = Arc::clone(&goes_on);
        tools::Place {
            db: self.st.db.clone(),
            actor: "local-owner".into(),
            access,
            origin,
            goes_on,
            ask: Arc::new(move |request, step| {
                if runs(request, &step) {
                    return eva_harness::ApprovalOutcome::Allow;
                }
                asked.lock().unwrap().push((request.clone(), step));
                match says_yes.load(std::sync::atomic::Ordering::SeqCst) {
                    true => eva_harness::ApprovalOutcome::Allow,
                    false => eva_harness::ApprovalOutcome::Declined(None),
                }
            }),
        }
    }

    /// One call of a tool, as a turn in the chat makes it.
    pub async fn call(&self, tool: &str, args: Value) -> eva_harness::ToolOutput {
        self.call_from(self.origin(), tool, args).await
    }

    pub async fn call_from(&self, origin: tools::Origin, tool: &str, args: Value) -> eva_harness::ToolOutput {
        self.call_of(self.offer(crate::agent_spaces::OtherComputers::Work, origin), tool, args).await
    }

    pub async fn call_of(&self, tools: Vec<Box<dyn eva_harness::Tool>>, tool: &str, args: Value) -> eva_harness::ToolOutput {
        let tool = tools.into_iter().find(|t| t.name() == tool).unwrap();
        let folder = self.st.db.data_dir();
        let ran = tokio::task::spawn_blocking(move || {
            let (folder, stop) = (eva_harness::Workspace::new(&folder).unwrap(), Default::default());
            tool.run(args, &eva_harness::ToolContext::new(&folder, &stop))
        });
        ran.await.unwrap()
    }

    pub async fn look(&self, args: Value) -> String {
        good(self.call(tools::LOOK, args).await)
    }

    pub async fn work(&self, args: Value) -> String {
        good(self.call(tools::WORK, args).await)
    }

    pub async fn refused(&self, args: Value) -> String {
        let ran = self.call(tools::WORK, args).await;
        assert!(ran.is_error, "{}", ran.content);
        ran.content
    }

    /// What Eva wrote into the chat by herself, with its kind.
    pub fn told(&self) -> Vec<(String, String)> {
        let all = self.st.db.list_messages_for_thread("eva", &self.thread, 50).unwrap();
        let notice = |m: &crate::db::ChatMessage| m.notices.iter().find(|n| [late::RESULT_CAME, late::WAITS].contains(&n.kind.as_str())).map(|n| n.kind.clone());
        all.into_iter().filter_map(|m| Some((notice(&m)?, m.content))).collect()
    }
}

fn good(ran: eva_harness::ToolOutput) -> String {
    assert!(!ran.is_error, "{}", ran.content);
    ran.content
}
