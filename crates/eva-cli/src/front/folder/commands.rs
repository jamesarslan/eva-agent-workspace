//! The "/" commands of a conversation in a folder that need its file, its model or its tools.

use super::{FolderSide, TITLE};
use crate::chat::commands::changes::{undo, undo_choices, unsure_heading, Undone};
use crate::chat::commands::eva::{wait_and_stop, wait_and_stop_queuing};
use crate::chat::commands::shared::{aside, choose_skill, context, export, shorter, what_eva_has, Skill, Then};
use crate::chat::first_row;
use crate::front::models::Chosen;
use crate::harness_cmd::{Connection, WHO};
use eva_agent::chats;
use eva_harness::{Kept, Message as Said, Model, Session};
use eva_tui::{Answer, Item, Keys, Message, Paint, Picker, Screen};
use std::collections::VecDeque;
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

const EMPTY: &str = "Nothing was said here yet.";
/// `/undo` belongs to one chat, and `eva run` makes a chat of its own.
const UNDO_IS_ELSEWHERE: &str = "/undo belongs to one chat. For what eva run or an earlier chat changed, open that one with /resume and type /undo there.";

/// Ask the model something with the talk so far, without tools. Nothing of it is kept.
pub(super) fn answer_beside(client: &dyn Model, mut talk: Vec<Said>, question: &str, stop: &AtomicBool) -> Result<String, String> {
    talk.push(Said::user(format!("{question}\n\n(A short question on the side. Answer it briefly from what you know and from this conversation, without tools.)")));
    match eva_turns::gauges::without_progress(|| client.complete_stream(&talk, &[], stop, &mut |_| {}, &mut |_| {})) {
        Ok(reply) if !reply.content.trim().is_empty() => Ok(reply.content),
        Ok(_) => Err("The model said nothing.".into()),
        Err(why) => Err(why.to_string()),
    }
}

/// The same messages for resume, scrollback and export. Leave tool output, automatic
/// notes, instructions and private reasoning out of all three.
pub(super) fn transcript(session: &Session) -> impl DoubleEndedIterator<Item = (bool, &str)> {
    session.messages().iter().filter_map(|message| match message {
        Said::User { content, .. } if message.begins_job() => Some((true, content.as_str())),
        Said::Assistant { content, .. } if !content.trim().is_empty() => Some((false, content.as_str())),
        _ => None,
    })
}

impl FolderSide {
    /// Run a "/" command.
    pub(super) fn act<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>, name: &str, rest: &str) -> io::Result<Then> {
        match name {
            "retry" => return self.retry(screen),
            "goal" => return self.set_goal(screen, rest),
            #[cfg(feature = "full")]
            "home" => {
                self.home = true;
                return Ok(Then::Leave);
            }
            "cd" => return self.other_folder(screen, rest),
            #[cfg(feature = "full")]
            crate::chat::commands::shared::WITH => {
                self.choose_model(screen, TITLE, rest)?;
            }
            _ => self.run(screen, name, rest)?,
        }
        Ok(Then::Stay)
    }

    fn run<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>, name: &str, rest: &str) -> io::Result<()> {
        match name {
            "new" => self.begin_new(screen),
            "resume" => self.resume(screen, rest),
            "scrollback" => {
                let mut lines = self.saved.current().into_iter().flat_map(transcript).peekable();
                if lines.peek().is_none() {
                    return screen.say(EMPTY, Paint::dim);
                }
                super::show_lines(screen, lines.map(|(mine, text)| (mine, text.to_owned())))
            }
            "model" => self.choose_model(screen, TITLE, rest).map(|_| ()),
            "effort" => self.effort(screen, rest),
            "status" => self.status(screen),
            "about" => self.about(screen),
            "skills" if self.engine.is_none() => screen.say("Eva is still looking at the folder. Try again in a moment.", Paint::dim),
            "skills" => choose_skill(screen, &self.known_skills(), rest),
            "undo" if self.last_archived.is_some() => {
                if let Some(undo) = self.last_archived.take() {
                    match crate::front::resume_list::undo_archive(&undo, crate::front::resume_list::now_secs()) {
                        Ok(()) => screen.say(&format!("Brought back \"{}\".", undo.title), Paint::dim),
                        Err(why) => {
                            self.last_archived = Some(undo);
                            screen.say(&why, Paint::bad)
                        }
                    }
                } else {
                    Ok(())
                }
            }
            "undo" | "redo" => self.undo(screen, name == "redo"),
            "background" => screen.say("Nothing is running right now. Press Ctrl+B or type /background while Eva works.", Paint::dim),
            "compact" => {
                let done = self.compact(screen, rest);
                self.keep_used();
                done
            }
            "find" => self.find(screen, rest),
            "context" => {
                let parts = self.saved.current().map(|session| session.parts());
                context(screen, parts.map(|parts| (parts.instructions as u64, parts.conversation as u64)), &self.meter.now())
            }
            "plugins" => what_eva_has(screen),
            "reload" => {
                self.stop_plugins();
                self.engine = None;
                self.look_for_tools();
                screen.say("Eva reads the rules, skills, programs and plugins of this folder again.", Paint::dim)
            }
            "add-dir" => self.add_folder(screen, rest),
            "btw" => {
                let done = self.aside(screen, rest);
                self.keep_used();
                done
            }
            "rewind" => self.rewind(screen),
            "fork" => match self.before(None) {
                Ok(()) => {
                    self.show(screen);
                    screen.say("This is a copy now. /resume opens the chat from before.", Paint::dim)
                }
                Err(why) => screen.say(&why, Paint::bad),
            },
            "export" => {
                let said: Vec<_> = self.saved.current().into_iter().flat_map(transcript).map(|(mine, text)| (mine, text.to_owned())).collect();
                let title = self.chat_title().or_else(|| {
                    said.iter().find(|(mine, _)| *mine).map(|(_, text)| text.split_whitespace().take(8).collect::<Vec<_>>().join(" "))
                });
                export(screen, Some(&self.root), &title.unwrap_or_default(), rest, &said)
            }
            _ => Ok(()),
        }
    }

    /// The model and the tools, once both are there. What is typed until then goes back into the line.
    fn ready<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>) -> io::Result<bool> {
        let mut typed = VecDeque::new();
        let ready = self.get_ready(screen, &mut typed);
        screen.work(None);
        screen.editor().give_back(typed.into_iter());
        ready
    }

    pub(super) fn known_skills(&self) -> Vec<Skill> {
        let Some(Ok(engine)) = &self.engine else { return Vec::new() };
        engine.harness.skills().iter().map(|skill| (skill.name.clone(), skill.description.clone())).collect()
    }

    /// The folder as the file tools name it.
    fn real_folder(&self) -> PathBuf {
        self.root.canonicalize().unwrap_or_else(|_| self.root.clone())
    }

    fn undo<K: Keys, W: Write>(&self, screen: &mut Screen<K, W>, redo: bool) -> io::Result<()> {
        let Some(session) = self.saved.current() else {
            screen.say(EMPTY, Paint::dim)?;
            return if redo { Ok(()) } else { screen.say(UNDO_IS_ELSEWHERE, Paint::dim) };
        };
        let (kept, root) = (Kept::beside(session.path()), self.real_folder());
        kept.finish_cut_off();
        let turn = kept.last_turn();
        let later_commands = if redo { Vec::new() } else { kept.later_commands(session) };
        let rounds = turn.map_or(1, |turn| session.rounds(turn));
        let missed = kept.missed(redo);
        let nothing = AtomicBool::new(false);
        let run = |look, also: &[String]| {
            let files = if redo {
                kept.redo(&root, look)
            } else {
                kept.undo(&root, None, look, &|path| also.iter().any(|p| p == path))
            }
            .map_err(|e| format!("That did not work: {e}"))?;
            if look && !redo && files.is_empty() && later_commands.is_empty() {
                nothing.store(true, Ordering::Relaxed);
            }
            let commands = turn
                .filter(|_| !redo && !files.is_empty())
                .map(|turn| kept.undo_commands(session, turn, &files))
                .unwrap_or_default();
            Ok(Undone {
                files,
                commands,
                later_commands: later_commands.clone(),
                missed: missed.clone(),
                rounds,
            })
        };
        undo(screen, redo, &run)?;
        if nothing.load(Ordering::Relaxed) { screen.say(UNDO_IS_ELSEWHERE, Paint::dim) } else { Ok(()) }
    }

    fn find<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>, words: &str) -> io::Result<()> {
        let hits = super::list::find_in_folder(&self.data, &self.root, words);
        if hits.is_empty() {
            return screen.say(&format!("No earlier chat in this folder has {words}."), Paint::dim);
        }
        let items = hits.iter().map(super::list::FolderHit::item).collect();
        let Some(chosen) = screen.pick("Open which chat?", Picker::new(items, 0), false)?.made() else { return Ok(()) };
        let hit = &hits[chosen[0]];
        if self.saved.current().is_some_and(|session| session.id() == hit.id) {
            return screen.say("You are in this chat.", Paint::dim);
        }
        match chats::open(&self.data, &hit.id, WHO) {
            Ok(opened) => self.go_on(screen, opened),
            Err(why) => self.busy(screen, &why, &hit.id),
        }
    }

    fn compact<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>, focus: &str) -> io::Result<()> {
        if self.saved.current().is_none_or(|session| session.messages().iter().all(|m| matches!(m, Said::System { .. }))) {
            return screen.say(EMPTY, Paint::dim);
        }
        if !self.ready(screen)? {
            return Ok(());
        }
        if let Some((agent, _)) = self.program {
            if let Some(session) = self.saved.current() {
                crate::front::programs::KeptProgram::clear(session.path());
            }
            self.estimate_context();
            self.show(screen);
            return screen.say(
                &format!(
                    "{} starts a fresh conversation on your next message, with a short handover.",
                    agent.label()
                ),
                Paint::dim,
            );
        }
        let (Some(connection), Some(Ok(engine))) = (&self.connection, &mut self.engine) else { return Ok(()) };
        let client = connection.with_files();
        let session = match self.saved.open(connection) {
            Ok(session) => session,
            Err(why) => return screen.say(&why, Paint::bad),
        };
        let meter = &self.meter;
        let focus = (!focus.trim().is_empty()).then_some(focus.trim());
        let (done, queued) = wait_and_stop_queuing(screen, "Eva writes a summary", |stop| {
            let window = connection.window();
            window.apply(&mut engine.harness, session);
            connection.counted_by(meter, &window);
            let done = eva_turns::gauges::without_progress(|| engine.harness.shorten_now_with(&client, session, focus, stop));
            (done, stop.load(Ordering::SeqCst))
        })?;
        match done {
            Some((Ok(Some(done)), _)) => {
                self.meter.shortened(done.after);
                self.queued.extend(queued);
                screen.say(&shorter(Some((done.before as u64, done.after as u64)), false), Paint::dim)
            }
            Some((Ok(None), true)) => screen.say("Stopped. Nothing was changed.", Paint::dim),
            Some((Ok(None), false)) => {
                self.queued.extend(queued);
                screen.say(&shorter(None, false), Paint::dim)
            }
            Some((Err(why), _)) => {
                if !queued.is_empty() {
                    screen.editor().give_back(queued);
                }
                screen.say(&why.to_string(), Paint::bad)
            }
            None => {
                if !queued.is_empty() {
                    screen.editor().give_back(queued);
                }
                screen.say("That stopped in the middle. Nothing is lost.", Paint::bad)
            }
        }
    }

    /// A question that is not kept, and no tools for it.
    fn aside<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>, question: &str) -> io::Result<()> {
        if !self.ready(screen)? {
            return Ok(());
        }
        if let Some((agent, _)) = self.program {
            return screen.say(
                &format!(
                    "/btw does not work with {}. Ask in the chat, or switch to another model with /model.",
                    agent.label()
                ),
                Paint::dim,
            );
        }
        let messages = self.saved.current().map(Session::view).unwrap_or_default();
        let Some(client) = self.connection.as_deref().map(Connection::with_files) else { return Ok(()) };
        let said = wait_and_stop(screen, "Eva thinks about it", |stop| (answer_beside(&client, messages, question, stop), stop.load(Ordering::SeqCst)))?;
        match said {
            Some((said, false)) => aside(screen, said),
            _ => Ok(()),
        }
    }

    /// Go on in a copy: a whole one, or up to before this message. The one from before stays.
    fn before(&mut self, turn: Option<u64>) -> Result<(), String> {
        let copy = {
            let session = self.saved.current().ok_or(EMPTY)?;
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |now| now.as_nanos());
            let id = format!("ws_{}", &eva_harness::checksum(format!("{} {now}", session.id()).as_bytes())[..10]);
            session.copy(&id, turn).map_err(|e| e.to_string())?;
            chats::open(&self.data, &id, WHO).map_err(|e| e.to_string())?
        };
        let (file, used) = (copy.0.path().to_path_buf(), self.meter.now());
        let same_folder = crate::harness_cmd::session_matches_folder(&copy.0, &self.root);
        self.saved.replace(Some(copy));
        self.asking.end_temporary_full_access();
        self.reset_goal_runtime();
        if same_folder {
            self.asking.keep_beside(&file);
        }
        if let Ok(used) = serde_json::to_string(&used) {
            let _ = eva_harness::keep_beside(&file, "used", &used);
        }
        self.load_steps();
        // For the person it is still the same conversation, so its counters go on.
        self.estimate_context();
        Ok(())
    }

    fn rewind<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>) -> io::Result<()> {
        let asked: Vec<(u64, String)> = self.saved.current().map(|session| session.asked().map(|(turn, text)| (turn, text.to_string())).collect()).unwrap_or_default();
        if asked.is_empty() {
            return screen.say(EMPTY, Paint::dim);
        }
        let items = asked.iter().map(|(_, text)| Item::new(first_row(text), "")).collect();
        let picker = Picker::new(items, asked.len() - 1);
        let Some(chosen) = screen.pick("Go back to before which message? This chat stays as it is.", picker, false)?.made() else { return Ok(()) };
        let (turn, text) = &asked[chosen[0]];
        let (files, root) = (self.saved.current().map(|session| Kept::beside(session.path())), self.real_folder());
        let changed = files.as_ref().and_then(|kept| kept.undo(&root, Some(*turn), true, &|_| true).ok()).unwrap_or_default();
        let changed: Vec<&eva_harness::Back> = changed.iter().filter(|file| file.stays.is_empty()).collect();
        let unsure: Vec<&str> = changed.iter().filter(|file| file.unsure).map(|file| file.path.as_str()).collect();
        if let Err(why) = self.before(Some(*turn)) {
            return screen.say(&why, Paint::bad);
        }
        self.show(screen);
        if !changed.is_empty() {
            if !unsure.is_empty() {
                screen.say(&format!("{} {}", unsure_heading(unsure.len()), unsure.join(", ")), Paint::dim)?;
            }
            let question = format!("Also take back {} {} that changed since then?", changed.len(), if changed.len() == 1 { "file" } else { "files" });
            let choices = undo_choices(changed.len() - unsure.len(), unsure.len());
            let also = match screen.choose(&question, &choices, || None)? {
                Answer::Key('a') => Some(true),
                Answer::Key('y') => Some(false),
                _ => None,
            };
            if let Some(also) = also {
                let done = files.map(|kept| kept.undo(&root, Some(*turn), false, &|_| also));
                if let Some(Err(why)) = done {
                    screen.say(&format!("The files could not be put back: {why}"), Paint::bad)?;
                }
            }
        }
        screen.editor().replace(text);
        screen.say("This is a new chat up to there, and your message is in the line.", Paint::dim)
    }

    fn retry<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>) -> io::Result<Then> {
        let last = self.saved.current().and_then(|session| session.asked().next_back().map(|(turn, text)| (turn, text.to_string())));
        let Some((turn, text)) = last else {
            screen.say(EMPTY, Paint::dim)?;
            return Ok(Then::Stay);
        };
        if let Err(why) = self.before(Some(turn)) {
            screen.say(&why, Paint::bad)?;
            return Ok(Then::Stay);
        }
        self.show(screen);
        screen.say("Once more, in a new chat. The one from before stays as it is.", Paint::dim)?;
        let mut message = Message::sent(&text);
        message.plain = true;
        Ok(Then::Say(message))
    }

    fn effort<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>, wanted: &str) -> io::Result<()> {
        let raw = wanted.trim();
        let Some(chosen) = self.chosen.clone().filter(|_| !raw.is_empty()) else {
            return self.choose_model(screen, TITLE, "").map(|_| ());
        };
        let offered = match &self.connection {
            Some(connection) => connection.offered_levels(),
            None => crate::front::models::offered_levels(&self.data, &chosen),
        };
        match decide_effort_choice(&self.name(), raw, offered.as_deref()) {
            Ok((effort, words)) => {
                let effort = if effort.is_empty() { "default".into() } else { effort };
                let chosen = Chosen { effort, ..chosen };
                self.keep_choice(&chosen);
                self.take(chosen);
                screen.say(&words, Paint::dim)
            }
            Err(words) => screen.say(&words, Paint::dim),
        }
    }
}

/// Validate `/effort <raw>` for a model named `name` with `offered` levels (`None` when a local
/// server did not say which levels it takes). Returns `(saved_effort, message)` or an error line.
fn decide_effort_choice(name: &str, raw: &str, offered: Option<&[&str]>) -> Result<(String, String), String> {
    if matches!(offered, Some([])) {
        return Err("This model has no levels.".into());
    }
    let wanted = raw.to_ascii_lowercase();
    if matches!(wanted.as_str(), "default" | "auto") {
        return Ok((String::new(), format!("{name} thinks at level default from your next message.")));
    }
    if matches!(wanted.as_str(), "off" | "none") {
        return match offered {
            Some([lowest, ..]) => Ok((
                (*lowest).into(),
                format!("{name} has no level {raw}. Using its lowest level, {lowest}, from your next message."),
            )),
            _ => Ok(("low".into(), format!("There is no level {raw}. Using low from your next message."))),
        };
    }
    match offered {
        Some(levels) if levels.contains(&wanted.as_str()) => {
            Ok((wanted.clone(), format!("{name} thinks at level {wanted} from your next message.")))
        }
        Some(levels) => Err(format!("There is no level {raw}. This model has {}.", levels.join(", "))),
        None if eva_router::EFFORT_LEVELS.contains(&wanted.as_str()) => {
            Ok((wanted.clone(), format!("{name} thinks at level {wanted} from your next message.")))
        }
        None => Err(format!("There is no level {raw}. Use {}, or default.", eva_router::EFFORT_LEVELS.join(", "))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eva_harness::{HarnessError, ModelProgress, ModelReply, ToolSpec};
    use eva_turns::LiveMeter;
    use std::sync::Arc;

    struct ProgressModel(Arc<dyn Fn(ModelProgress) + Send + Sync>);

    impl Model for ProgressModel {
        fn complete(&self, _: &[Said], _: &[ToolSpec], _: &mut dyn FnMut(&str)) -> Result<ModelReply, HarnessError> {
            (self.0)(ModelProgress::Reads { done: 0, total: 3_400 });
            (self.0)(ModelProgress::Writes { per_second: 42.0 });
            Ok(ModelReply {
                content: "Short side answer.".into(),
                reasoning: None,
                tool_calls: Vec::new(),
                finish_reason: eva_harness::FinishReason::Stop,
                usage: None,
                provider_data: None,
            })
        }
    }

    #[test]
    fn answer_beside_does_not_leak_progress_into_the_running_turns_meter() {
        let meter = LiveMeter::default();
        let client = ProgressModel(meter.on_progress());
        let stop = AtomicBool::new(false);
        let reply = answer_beside(&client, vec![Said::user("main")], "side?", &stop).unwrap();
        assert_eq!(reply, "Short side answer.");
        assert_eq!((meter.now().reading, meter.now().speed), (None, None));
    }

    #[test]
    fn effort_choice_validates_every_model_and_maps_off_and_none() {
        let four = ["low", "medium", "high", "xhigh"];
        assert_eq!(
            decide_effort_choice("Demo", "banana", Some(&four)),
            Err("There is no level banana. This model has low, medium, high, xhigh.".into())
        );
        assert_eq!(
            decide_effort_choice("Demo", "banana", None),
            Err("There is no level banana. Use low, medium, high, xhigh, max, or default.".into())
        );
        assert_eq!(decide_effort_choice("Demo", "banana", Some(&[])), Err("This model has no levels.".into()));
        assert_eq!(decide_effort_choice("Demo", "off", Some(&[])), Err("This model has no levels.".into()));
        assert_eq!(
            decide_effort_choice("Demo", "off", Some(&["high", "max"])),
            Ok(("high".into(), "Demo has no level off. Using its lowest level, high, from your next message.".into()))
        );
        assert_eq!(
            decide_effort_choice("Demo", "none", None),
            Ok(("low".into(), "There is no level none. Using low from your next message.".into()))
        );
        assert_eq!(
            decide_effort_choice("Demo", "HIGH", Some(&four)),
            Ok(("high".into(), "Demo thinks at level high from your next message.".into()))
        );
        assert_eq!(
            decide_effort_choice("Demo", "auto", Some(&four)),
            Ok((String::new(), "Demo thinks at level default from your next message.".into()))
        );
    }

    fn folder_side_with_session() -> (tempfile::TempDir, FolderSide, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let (data, root) = (dir.path().join("data"), dir.path().join("demo-repo"));
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&root).unwrap();
        let chat = chats::create(&data, &root.to_string_lossy(), WHO).unwrap();
        let session_path = chat.0.path().to_path_buf();
        let seed = crate::front::start::Seed {
            data: data.clone(),
            folder: root.clone(),
            wishes: crate::terminal::Wishes::read(&data, None),
            last: crate::front::last::Last::default(),
            full_access: false,
        };
        let mut side = FolderSide::new(seed, crate::chat::ChatArgs::of(&[]).common, crate::front::behind::Which::New);
        side.saved.replace(Some(chat));
        (dir, side, root, session_path)
    }

    #[test]
    fn resume_fills_scrollback_with_recent_exchanges_and_offers_the_rest() {
        use eva_tui::testing::Reader;
        use eva_tui::Motion;

        let (_dir, mut side, _, _) = folder_side_with_session();
        let (mut screen, paper) = Reader::sit((80, 24), vec![]);
        side.run(&mut screen, "scrollback", "").unwrap();
        assert!(paper.text().contains(EMPTY));

        let session = side.saved.current_mut().unwrap();
        session.append_message(Said::system("hidden instructions")).unwrap();
        for n in 1..=8 {
            session.append_message(Said::user(format!("Question {n}"))).unwrap();
            session.append_message(Said::assistant(format!("Answer {n}"), None, vec![])).unwrap();
        }
        session.append_message(Said::user(format!("{} hidden note", eva_harness::FROM_EVA))).unwrap();
        session.append_message(Said::tool_result("1", "demo", "hidden result", false)).unwrap();
        session.append_message(Said::assistant("Finished\x1b[2J.", Some("hidden thought".into()), vec![])).unwrap();

        let resume = |height, motion| {
            let (mut screen, paper) = Reader::sit((80, height), vec![]);
            screen.set_motion(motion);
            super::super::show_recent(&mut screen, session, transcript(session).count()).unwrap();
            paper.text()
        };
        let short = resume(8, Motion::Full);
        assert!(short.contains("/scrollback") && !short.contains("Question 4") && !short.contains("Answer 4"), "{short:?}");
        assert!(short.contains("Question 5") && short.contains("Answer 5") && short.contains("Finished."), "{short:?}");
        assert!(!short.contains("Answer 8") && !short.contains("hidden"), "{short:?}");
        assert!(resume(24, Motion::Full).contains("Question 1"));
        let words = resume(24, Motion::Words);
        assert!(!words.contains("Question 7") && words.contains("Question 8") && words.contains("Finished."), "{words:?}");

        side.run(&mut screen, "scrollback", "").unwrap();
        let text = paper.text();
        for label in ["Question 1", "Answer 1", "Question 8", "Answer 8", "Finished."] {
            assert_eq!(text.matches(label).count(), 1, "{text:?}");
        }
        assert!(text.find("Answer 1").unwrap() < text.find("Question 8").unwrap());
        for forbidden in ["hidden", "\x1b[?1049h", "\x1b[2J", "\x1b[3J"] {
            assert!(!text.contains(forbidden), "{text:?}");
        }
    }

    #[test]
    fn temporary_full_access_ends_only_after_a_successful_chat_switch() {
        use crate::asking_off::FullFor;
        use eva_tui::testing::{press, Reader};
        let (_dir, mut side, root, _) = folder_side_with_session();
        let original = side.saved.current().unwrap().id().to_owned();
        let (mut other, held) = chats::create(&side.data, &root.to_string_lossy(), WHO).unwrap();
        // The first model header records the folder that /resume checks before opening the chat.
        other.use_model("local:demo", Default::default()).unwrap();
        other.append_message(Said::user("Another question")).unwrap();
        let id = other.id().to_owned();
        side.decided = true;
        let (mut screen, paper) = Reader::sit((100, 24), vec![("Go on in a copy", vec![press(eva_tui::KeyCode::Esc)])]);
        side.asking.choose_full_access(FullFor::Conversation);
        assert!(!side.asking.full_goes_along());
        side.other_folder(&mut screen, "missing").unwrap();
        assert!(side.next.is_none() && side.asking.full());
        side.resume(&mut screen, &id).unwrap();
        assert!(paper.text().contains("Go on in a copy"), "{}", paper.text());
        assert_eq!(side.saved.current().unwrap().id(), original);
        assert!(side.asking.full(), "Esc left the original conversation open");

        drop((other, held));
        side.chosen_first = true; // Keep the model choice local to this test.
        side.resume(&mut screen, &id).unwrap();
        assert_eq!(side.saved.current().unwrap().id(), id, "{}", paper.text());
        assert!(!side.asking.full() && !side.asking.opened().everywhere());
        side.asking.choose_full_access(FullFor::Conversation);
        side.resume(&mut screen, &id).unwrap();
        assert!(side.asking.full(), "already in this chat");
        side.before(None).unwrap();
        assert!(!side.asking.full(), "a fork has a new chat ID");
        side.asking.choose_full_access(FullFor::Conversation);
        side.begin_new(&mut screen).unwrap();
        assert!(!side.asking.full() && !side.asking.now().all);
    }

    fn add_missed_to_last_index(session_path: &std::path::Path, msg: &str) {
        let index = session_path.with_extension("before").join("index.jsonl");
        let text = std::fs::read_to_string(&index).unwrap();
        let mut lines: Vec<String> = text.lines().map(String::from).collect();
        let mut last: serde_json::Value = serde_json::from_str(lines.last().unwrap()).unwrap();
        last["missed"] = serde_json::json!([msg]);
        *lines.last_mut().unwrap() = last.to_string();
        std::fs::write(&index, lines.join("\n") + "\n").unwrap();
    }

    #[test]
    fn undo_says_elsewhere_only_when_nothing_was_there_to_undo() {
        use eva_tui::testing::{key, Reader};
        let (_dir, side, root, session_path) = folder_side_with_session();
        let real_root = root.canonicalize().unwrap();
        let kept = Kept::beside(&session_path);
        let before_dir = session_path.with_extension("before");
        let flat = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");

        // Nothing changed yet: prints UNDO_IS_ELSEWHERE.
        let (mut screen, paper) = Reader::sit((100, 24), vec![]);
        side.undo(&mut screen, false).unwrap();
        assert!(flat(&paper.text()).contains(UNDO_IS_ELSEWHERE), "empty chat: {}", paper.text());

        // Turn 1 changes a.txt; put a no-op entry in undone.jsonl so last_change returns None while Turn 1 is undoable.
        let file_a = real_root.join("a.txt");
        std::fs::write(&file_a, "v1\n").unwrap();
        kept.write(1, "c1", &file_a, "a.txt", "v2\n").unwrap();
        let noop_undone = serde_json::json!({
            "entries": [{
                "number": 99, "turn": 2, "call": "c99", "file": real_root.join("noop.txt").to_string_lossy(),
                "change": { "path": "noop.txt", "added": 1, "removed": 1 },
                "before": "nothing", "was": "same", "is": "same", "size": 0
            }],
            "files": []
        });
        std::fs::write(before_dir.join("undone.jsonl"), format!("{noop_undone}\n")).unwrap();

        // Declining ("Nothing was changed.") must not print UNDO_IS_ELSEWHERE.
        let (mut screen, paper) = Reader::sit((100, 24), vec![("[y] Yes", vec![key('n')])]);
        side.undo(&mut screen, false).unwrap();
        let seen = flat(&paper.text());
        assert!(seen.contains("Nothing was changed.") && !seen.contains(UNDO_IS_ELSEWHERE), "declined: {seen}");

        // All files stayed ("Nothing was changed.") must not print UNDO_IS_ELSEWHERE.
        std::fs::write(&file_a, "hand\n").unwrap();
        let (mut screen, paper) = Reader::sit((100, 24), vec![]);
        side.undo(&mut screen, false).unwrap();
        let seen = flat(&paper.text());
        assert!(seen.contains("Nothing was changed.") && !seen.contains(UNDO_IS_ELSEWHERE), "stayed: {seen}");

        // Putting files back must not print UNDO_IS_ELSEWHERE.
        std::fs::write(&file_a, "v2\n").unwrap();
        let (mut screen, paper) = Reader::sit((100, 24), vec![("[y] Yes", vec![key('y')])]);
        side.undo(&mut screen, false).unwrap();
        let seen = flat(&paper.text());
        assert!(seen.contains("1 file is as before Eva's changes") && !seen.contains(UNDO_IS_ELSEWHERE), "put back: {seen}");

        // Now nothing is left to undo (even though undone.jsonl is non-empty): prints UNDO_IS_ELSEWHERE.
        let (mut screen, paper) = Reader::sit((100, 24), vec![]);
        side.undo(&mut screen, false).unwrap();
        let seen = flat(&paper.text());
        assert!(seen.contains("There is no change of Eva to take back here.") && seen.contains(UNDO_IS_ELSEWHERE), "all undone: {seen}");

        // Error while undoing must not print UNDO_IS_ELSEWHERE.
        let file_b = real_root.join("b.txt");
        std::fs::write(&file_b, "b1\n").unwrap();
        kept.write(3, "c3", &file_b, "b.txt", "b2\n").unwrap();
        let _ = std::fs::remove_file(before_dir.join("undone.jsonl"));
        std::fs::create_dir(before_dir.join("undone.jsonl")).unwrap();
        let (mut screen, paper) = Reader::sit((100, 24), vec![("[y] Yes", vec![key('y')])]);
        side.undo(&mut screen, false).unwrap();
        let seen = flat(&paper.text());
        assert!(seen.contains("That did not work:") && !seen.contains(UNDO_IS_ELSEWHERE), "error: {seen}");
    }

    #[test]
    fn undo_reads_missed_from_the_turn_it_undoes_and_never_from_an_already_undone_turn() {
        use eva_tui::testing::{key, Reader};
        let (_dir, side, root, session_path) = folder_side_with_session();
        let real_root = root.canonicalize().unwrap();
        let kept = Kept::beside(&session_path);

        // Turn 1 has no missed warning; Turn 2 has one.
        let (file_a, file_b) = (real_root.join("a.txt"), real_root.join("b.txt"));
        std::fs::write(&file_a, "a1\n").unwrap();
        std::fs::write(&file_b, "b1\n").unwrap();
        kept.write(1, "c1", &file_a, "a.txt", "a2\n").unwrap();
        kept.write(2, "c2", &file_b, "b.txt", "b2\n").unwrap();
        let warn2 = "A command changed more files than Eva kept.";
        add_missed_to_last_index(&session_path, warn2);

        // Undoing Turn 2 shows Turn 2's warning.
        let (mut screen, paper) = Reader::sit((100, 24), vec![("[y] Yes", vec![key('y')])]);
        side.undo(&mut screen, false).unwrap();
        assert!(paper.text().contains(warn2), "turn 2 undo: {}", paper.text());

        // Next /undo is about Turn 1: must NOT show Turn 2's already-undone warning.
        let (mut screen, paper) = Reader::sit((100, 24), vec![("[y] Yes", vec![key('y')])]);
        side.undo(&mut screen, false).unwrap();
        let seen = paper.text();
        assert!(seen.contains("a.txt") && !seen.contains(warn2), "turn 1 undo leaked turn 2 missed: {seen}");

        // Third /undo has no turn left: must show no missed warning.
        let (mut screen, paper) = Reader::sit((100, 24), vec![]);
        side.undo(&mut screen, false).unwrap();
        assert!(!paper.text().contains(warn2), "empty undo leaked missed: {}", paper.text());

        // Reverse: Turn 1 has a missed warning and Turn 2 does not. After Turn 2 is undone, /undo for Turn 1 must show Turn 1's warning.
        let (_dir2, side2, root2, session_path2) = folder_side_with_session();
        let real_root2 = root2.canonicalize().unwrap();
        let kept2 = Kept::beside(&session_path2);
        let (file_c, file_d) = (real_root2.join("c.txt"), real_root2.join("d.txt"));
        std::fs::write(&file_c, "c1\n").unwrap();
        std::fs::write(&file_d, "d1\n").unwrap();
        kept2.write(1, "c1", &file_c, "c.txt", "c2\n").unwrap();
        let warn1 = "5 more files changed. Eva did not keep them, so Undo leaves them.";
        add_missed_to_last_index(&session_path2, warn1);
        kept2.write(2, "c2", &file_d, "d.txt", "d2\n").unwrap();

        let (mut screen, paper) = Reader::sit((100, 24), vec![("[y] Yes", vec![key('y')])]);
        side2.undo(&mut screen, false).unwrap();
        assert!(!paper.text().contains(warn1), "turn 2 undo should not show turn 1 warning: {}", paper.text());

        let (mut screen, paper) = Reader::sit((100, 24), vec![("[y] Yes", vec![key('n')])]);
        side2.undo(&mut screen, false).unwrap();
        assert!(paper.text().contains(warn1), "turn 1 undo missing its own warning: {}", paper.text());
    }
}
