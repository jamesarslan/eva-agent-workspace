//! Advance notice when switching destinations mid-chat would send earlier chat text elsewhere.

use crate::front::models::{self, Chosen};
use crate::front::programs::{self, KeptProgram};
use crate::harness_cmd::{BY_KEY, BY_SERVICE_ACCOUNT};
use crate::ConfiguredLane;
use eva_doctor::LaneKeySource;
use eva_harness::{Message as Said, Session, SessionRecord};
use eva_plugins::sign_ins::{SERVICES, WITH_CARE};
use eva_programs::{handoff_reach, Agent, HandoffReach};
use std::io::BufRead;
use std::path::Path;

#[derive(PartialEq, Eq)]
enum Place {
    Program(String),
    VertexSignIn(String),
    VertexService(String),
    VertexKey(String),
    ChatGpt(String),
    Server { base: String, key: String, local: bool },
    Lane(String),
}

impl Place {
    fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::VertexSignIn(a), Self::VertexSignIn(b)) => a == b || a.is_empty() || b.is_empty(),
            (Self::Server { base: a, key: ka, .. }, Self::Server { base: b, key: kb, .. }) => a == b && ka == kb,
            _ => self == other,
        }
    }

    fn label(&self, from: Option<&Self>) -> String {
        match self {
            Self::Program(id) => Agent::parse(id).map_or("another model", Agent::label).into(),
            Self::Lane(_) => "another model".into(),
            Self::VertexSignIn(_) if matches!(from, Some(Self::VertexSignIn(_))) => "another Vertex AI project".into(),
            Self::VertexSignIn(_) => "Vertex AI".into(),
            Self::VertexService(_) if matches!(from, Some(Self::VertexService(_))) => "another Vertex AI service account".into(),
            Self::VertexService(_) => "Vertex AI (service account)".into(),
            Self::VertexKey(_) if matches!(from, Some(Self::VertexKey(_))) => "another Vertex AI API key".into(),
            Self::VertexKey(_) => "Vertex AI (API key)".into(),
            Self::ChatGpt(_) if matches!(from, Some(Self::ChatGpt(_))) => "another ChatGPT account".into(),
            Self::ChatGpt(_) => "your ChatGPT plan".into(),
            Self::Server { base, local, .. } => {
                let same = matches!(from, Some(Self::Server { base: b, .. }) if b == base);
                if let Some(name) = service_name(base) {
                    if same { format!("another {name} account") } else { name.into() }
                } else if *local {
                    if matches!(from, Some(Self::Server { local: true, .. })) { "another local server" } else { "a local server" }.into()
                } else if same {
                    "another account on that server".into()
                } else {
                    "another model server".into()
                }
            }
        }
    }
}

/// Return a short, plain warning when switching to `to` can send earlier text from `session` to a
/// different destination on the next message.
pub(super) fn notice(data: &Path, folder: &Path, session: &Session, before: Option<&Chosen>, to: &Chosen) -> Option<String> {
    notice_with_lanes(&models::lanes(data), folder, session, before, to)
}

pub(super) fn notice_with_lanes(lanes: &[ConfiguredLane], folder: &Path, session: &Session, before: Option<&Chosen>, to: &Chosen) -> Option<String> {
    let to_place = place_of(lanes, to, None)?;
    let from_place = before.and_then(|c| place_of(lanes, c, None));
    if from_place.as_ref().is_some_and(|from| from.same(&to_place)) {
        return None;
    }
    let answered = answered_by(session).and_then(|(c, sign_in)| place_of(lanes, &c, sign_in.as_deref()));
    if answered.as_ref().is_some_and(|seen| seen.same(&to_place)) || (answered.is_none() && from_place.is_none()) {
        return None;
    }
    let action = send_phrase(folder, session, to)?;
    let dest = to_place.label(answered.as_ref().or(from_place.as_ref()));
    Some(format!("Next message {action} to {dest}. /new starts fresh."))
}

/// Header active at the last non-system message or summary, ignoring unsent picker headers.
fn answered_by(session: &Session) -> Option<(Chosen, Option<String>)> {
    let file = std::fs::File::open(session.path()).ok()?;
    let (mut current, mut answered) = (None, None);
    for line in std::io::BufReader::new(file).lines().map_while(Result::ok) {
        match SessionRecord::read(line.trim()) {
            Ok(SessionRecord::Header { model, settings, .. }) => current = Some((model, settings)),
            Ok(SessionRecord::Message { message, .. }) if !matches!(message, Said::System { .. }) && current.is_some() => answered = current.clone(),
            Ok(SessionRecord::Summary { .. }) if current.is_some() => answered = current.clone(),
            _ => {}
        }
    }
    let (model, settings) = answered?;
    Some((Chosen::of_header(&model, &settings)?, settings.get("sign_in").cloned()))
}

fn send_phrase(folder: &Path, session: &Session, to: &Chosen) -> Option<&'static str> {
    if to.is_program() {
        let agent = Agent::parse(&to.program)?;
        if KeptProgram::load(session.path()).is_some_and(|k| k.messages == session.messages().len() && k.program == agent.id() && k.folder == folder) {
            return None;
        }
        let non_text = session.messages().iter().any(|m| match m {
            Said::User { images, .. } => !images.is_empty(),
            Said::Assistant { tool_calls, .. } => !tool_calls.is_empty(),
            Said::Tool { .. } => true,
            Said::System { .. } => false,
        });
        return match handoff_reach(&programs::prior_messages(session)) {
            HandoffReach::None => None,
            HandoffReach::Partial => Some("will send part of this chat"),
            HandoffReach::Whole if non_text => Some("will send part of this chat"),
            HandoffReach::Whole => Some("will send this chat"),
        };
    }
    let has_content = session.latest_summary().is_some() || session.messages().iter().any(|m| match m {
        Said::System { .. } => false,
        Said::User { content, images } | Said::Tool { content, images, .. } => !content.trim().is_empty() || !images.is_empty(),
        Said::Assistant { content, tool_calls, .. } => !content.trim().is_empty() || !tool_calls.is_empty(),
    });
    if !has_content {
        return None;
    }
    Some(if session.latest_summary().is_some() || session.shortened_results().is_some() {
        "can send a shortened chat"
    } else {
        "can send up to this whole chat"
    })
}

fn place_of(lanes: &[ConfiguredLane], chosen: &Chosen, sign_in: Option<&str>) -> Option<Place> {
    if !chosen.program.is_empty() {
        let id = Agent::parse(&chosen.program).map_or_else(|| chosen.program.trim().to_ascii_lowercase(), |a| a.id().into());
        return Some(Place::Program(id));
    }
    if let Some(lane) = (!chosen.lane.is_empty()).then(|| lanes.iter().find(|l| l.id == chosen.lane)).flatten() {
        return Some(match lane.kind.as_str() {
            "vertex" if crate::lane_credentials_file(lane).is_some() => Place::VertexService(lane.id.clone()),
            "vertex" => lane_key_id(lane).map_or_else(|| Place::VertexSignIn(lane.reach.project_id.trim().into()), Place::VertexKey),
            "codex" => Place::ChatGpt("chatgpt".into()),
            _ => {
                let raw = if lane.reach.base_url.is_empty() { &chosen.server } else { &lane.reach.base_url };
                if raw.is_empty() { Place::Lane(lane.id.clone()) } else { server_place(raw, lane_key_id(lane).unwrap_or_default(), &lane.label) }
            }
        });
    }
    if !chosen.account.is_empty() {
        return Some(Place::ChatGpt(chosen.account.trim().into()));
    }
    if chosen.provider.eq_ignore_ascii_case("chatgpt") {
        return Some(Place::ChatGpt("chatgpt".into()));
    }
    if chosen.provider.eq_ignore_ascii_case("vertex") || !chosen.project.is_empty() {
        return Some(match sign_in {
            Some(BY_KEY) => {
                Place::VertexKey(if chosen.lane.is_empty() { "api_key".into() } else { format!("lane:{}", chosen.lane) })
            }
            Some(BY_SERVICE_ACCOUNT) => {
                Place::VertexService(chosen.lane.clone())
            }
            _ => Place::VertexSignIn(chosen.project.trim().into()),
        });
    }
    if !chosen.server.is_empty() {
        let key = if !chosen.key_env.trim().is_empty() {
            format!("env:{}", chosen.key_env.trim())
        } else if !chosen.lane.is_empty() && !eva_harness::is_nearby(&chosen.server) {
            format!("lane:{}", chosen.lane)
        } else {
            String::new()
        };
        return Some(server_place(&chosen.server, key, &chosen.name));
    }
    (!chosen.lane.is_empty()).then(|| Place::Lane(chosen.lane.clone()))
}

fn lane_key_id(lane: &ConfiguredLane) -> Option<String> {
    match lane.key_spec.as_ref().map(|spec| &spec.source) {
        Some(LaneKeySource::KeyFile(_)) => Some(format!("file:{}", lane.id)),
        Some(LaneKeySource::CredentialsFile(_)) => None,
        Some(LaneKeySource::EnvVar(name)) => Some(format!("env:{name}")),
        Some(LaneKeySource::Vault(slot)) => Some(format!("vault:{slot}")),
        Some(LaneKeySource::InlinePresent) => Some(format!("inline:{}", lane.id)),
        None if !lane.reach.inline_key.is_empty() => Some(format!("inline:{}", lane.id)),
        None => None,
    }
}

fn service_name(base: &str) -> Option<&'static str> {
    SERVICES.iter().copied().chain(WITH_CARE).find(|s| models::normalized_server(s.address) == base).map(|s| s.name)
}

fn server_place(raw_url: &str, key: String, label: &str) -> Place {
    let base = models::normalized_server(raw_url);
    let local = service_name(&base).is_none() && eva_harness::is_nearby(raw_url) && !models::names_a_place(label);
    Place::Server { base, key, local }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::LaneReach;
    use eva_doctor::LaneKeySpec;
    use eva_harness::session::ShortenedResults;
    use eva_harness::ToolCall;
    use std::collections::BTreeMap;

    fn make_session(dir: &Path, id: &str) -> Session {
        Session::create(dir, id).unwrap()
    }

    fn openai_lane(id: &str, label: &str, base_url: &str, source: Option<LaneKeySource>) -> ConfiguredLane {
        ConfiguredLane {
            id: id.into(),
            label: label.into(),
            kind: "openai".into(),
            key_spec: source.map(|source| LaneKeySpec { lane_id: id.into(), label: label.into(), source }),
            reach: LaneReach { base_url: base_url.into(), model: "demo-32b".into(), ..LaneReach::default() },
        }
    }

    fn vertex_lane(id: &str, project_id: &str, source: Option<LaneKeySource>) -> ConfiguredLane {
        ConfiguredLane {
            id: id.into(),
            label: id.into(),
            kind: "vertex".into(),
            key_spec: source.map(|source| LaneKeySpec { lane_id: id.into(), label: id.into(), source }),
            reach: LaneReach {
                project_id: project_id.into(),
                location: "global".into(),
                model: "gemini-4-carbon".into(),
                ..LaneReach::default()
            },
        }
    }

    #[test]
    fn no_notice_on_empty_or_system_only_chat() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("demo-repo");
        let mut session = make_session(dir.path(), "empty");
        let local = Chosen { server: "http://127.0.0.1:8080/v1".into(), model: "demo-32b".into(), ..Chosen::default() };
        let agy = Chosen { program: "agy".into(), model: "gemini-4-carbon".into(), ..Chosen::default() };

        assert_eq!(notice_with_lanes(&[], &folder, &session, Some(&local), &agy), None);
        session.append_message(Said::system("Folder instructions.")).unwrap();
        assert_eq!(notice_with_lanes(&[], &folder, &session, Some(&local), &agy), None);
        session.append_message(Said::user("   \n  ")).unwrap();
        assert_eq!(notice_with_lanes(&[], &folder, &session, Some(&local), &agy), None);
    }

    #[test]
    fn program_switch_distinguishes_whole_vs_partial_history() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("demo-repo");
        let local = Chosen { server: "http://127.0.0.1:8080/v1".into(), model: "demo-32b".into(), ..Chosen::default() };
        let agy = Chosen { program: "agy".into(), model: "gemini-4-carbon".into(), ..Chosen::default() };

        let mut short = make_session(dir.path(), "short");
        short.append_message(Said::user("Check main.rs")).unwrap();
        short.append_message(Said::assistant("Looks clean.", None, Vec::new())).unwrap();
        assert_eq!(
            notice_with_lanes(&[], &folder, &short, Some(&local), &agy).as_deref(),
            Some("Next message will send this chat to Antigravity. /new starts fresh.")
        );

        let mut many = make_session(dir.path(), "many");
        for i in 0..10 {
            if i % 2 == 0 {
                many.append_message(Said::user(format!("Question {i}"))).unwrap();
            } else {
                many.append_message(Said::assistant(format!("Answer {i}"), None, Vec::new())).unwrap();
            }
        }
        assert_eq!(
            notice_with_lanes(&[], &folder, &many, Some(&local), &agy).as_deref(),
            Some("Next message will send part of this chat to Antigravity. /new starts fresh.")
        );

        let mut clipped = make_session(dir.path(), "clipped");
        clipped.append_message(Said::user("w".repeat(700))).unwrap();
        assert_eq!(
            notice_with_lanes(&[], &folder, &clipped, Some(&local), &agy).as_deref(),
            Some("Next message will send part of this chat to Antigravity. /new starts fresh.")
        );

        let mut with_tools = make_session(dir.path(), "tools");
        with_tools.append_message(Said::user("Read README")).unwrap();
        let call = ToolCall { id: "c1".into(), name: "read_file".into(), arguments: "{}".into(), provider_data: None };
        with_tools.append_message(Said::assistant("Reading.", None, vec![call])).unwrap();
        with_tools.append_message(Said::tool_result("c1", "read_file", "contents", false)).unwrap();
        assert_eq!(
            notice_with_lanes(&[], &folder, &with_tools, Some(&local), &agy).as_deref(),
            Some("Next message will send part of this chat to Antigravity. /new starts fresh.")
        );
    }

    #[test]
    fn non_program_switch_is_upfront_about_uncertain_or_shortened_coverage() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("demo-repo");
        let agy = Chosen { program: "agy".into(), model: "gemini-4-carbon".into(), ..Chosen::default() };
        let openai = Chosen {
            server: "https://api.openai.com/v1".into(),
            key_env: "OPENAI_API_KEY".into(),
            model: "demo-gpt".into(),
            ..Chosen::default()
        };

        let mut session = make_session(dir.path(), "nonprog");
        session.append_message(Said::user("First question")).unwrap();
        session.append_message(Said::assistant("First reply", None, Vec::new())).unwrap();
        assert_eq!(
            notice_with_lanes(&[], &folder, &session, Some(&agy), &openai).as_deref(),
            Some("Next message can send up to this whole chat to OpenAI. /new starts fresh.")
        );

        session.append_summary(2, "Summary of earlier turn.").unwrap();
        assert_eq!(
            notice_with_lanes(&[], &folder, &session, Some(&agy), &openai).as_deref(),
            Some("Next message can send a shortened chat to OpenAI. /new starts fresh.")
        );

        let mut trimmed = make_session(dir.path(), "trimmed");
        trimmed.append_message(Said::user("Run check")).unwrap();
        trimmed.append_message(Said::tool_result("c1", "run_command", "ok", false)).unwrap();
        trimmed.shorten_results(ShortenedResults { through_message: 2, keep_chars: 120 }).unwrap();
        assert_eq!(
            notice_with_lanes(&[], &folder, &trimmed, Some(&agy), &openai).as_deref(),
            Some("Next message can send a shortened chat to OpenAI. /new starts fresh.")
        );
    }

    #[test]
    fn no_notice_for_same_destination_thinking_change_kept_program_or_switch_back() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("demo-repo");
        let lanes = vec![
            openai_lane("local", "Demo 32B", "http://localhost:8080/v1", None),
            openai_lane("openai-a", "OpenAI", "https://api.openai.com/v1", Some(LaneKeySource::EnvVar("OPENAI_API_KEY".into()))),
            vertex_lane("v-signin", "demo-project-a", None),
        ];

        let mut session = make_session(dir.path(), "same");
        session.use_model("local:demo-32b", BTreeMap::from([("lane".into(), "local".into()), ("server".into(), "http://localhost:8080/v1".into())])).unwrap();
        session.append_message(Said::user("Hello")).unwrap();
        session.append_message(Said::assistant("Hi there.", None, Vec::new())).unwrap();

        let agy_low = Chosen { program: "agy".into(), model: "gemini-4-carbon".into(), effort: "low".into(), ..Chosen::default() };
        let agy_high = Chosen { program: "agy".into(), model: "gemini-4-carbon".into(), effort: "high".into(), ..Chosen::default() };
        assert_eq!(notice_with_lanes(&lanes, &folder, &session, Some(&agy_low), &agy_high), None);

        let local_lane = Chosen { lane: "local".into(), model: "demo-32b".into(), ..Chosen::default() };
        let local_ip = Chosen { server: "http://127.0.0.1:8080".into(), model: "demo-8b".into(), ..Chosen::default() };
        assert_eq!(notice_with_lanes(&lanes, &folder, &session, Some(&local_lane), &local_ip), None);

        let oai_lane = Chosen { lane: "openai-a".into(), model: "model-1".into(), ..Chosen::default() };
        let oai_direct = Chosen {
            server: "https://api.openai.com/v1".into(),
            key_env: "OPENAI_API_KEY".into(),
            model: "model-2".into(),
            ..Chosen::default()
        };
        assert_eq!(notice_with_lanes(&lanes, &folder, &session, Some(&oai_lane), &oai_direct), None);

        let v_chat = Chosen { provider: "vertex".into(), model: "gemini-4-carbon".into(), ..Chosen::default() };
        let v_lane = Chosen { lane: "v-signin".into(), model: "gemini-4-neon".into(), ..Chosen::default() };
        assert_eq!(notice_with_lanes(&lanes, &folder, &session, Some(&v_chat), &v_lane), None);

        let gpt_a = Chosen { account: "own_1".into(), model: "model-a".into(), ..Chosen::default() };
        let gpt_b = Chosen { account: "own_1".into(), model: "model-b".into(), ..Chosen::default() };
        assert_eq!(notice_with_lanes(&lanes, &folder, &session, Some(&gpt_a), &gpt_b), None);

        // Switching back to the destination that answered the transcript emits no warning.
        assert_eq!(notice_with_lanes(&lanes, &folder, &session, Some(&agy_low), &local_lane), None);

        // Even if the model picker already saved a new header with no new message after it,
        // `answered_by` still knows `local` answered: resuming with `agy` warns, returning to `local` does not.
        session.use_model("local:gemini-4-carbon", BTreeMap::from([("program".into(), "agy".into())])).unwrap();
        assert_eq!(
            notice_with_lanes(&lanes, &folder, &session, None, &agy_low).as_deref(),
            Some("Next message will send this chat to Antigravity. /new starts fresh.")
        );
        assert_eq!(notice_with_lanes(&lanes, &folder, &session, Some(&agy_low), &local_lane), None);

        // Program with a matching KeptProgram session resumes without handover -> no notice.
        KeptProgram {
            program: "agy".into(),
            session: "s-1".into(),
            folder: folder.clone(),
            messages: session.messages().len(),
            total_cost_usd: 0.0,
        }
        .save(session.path());
        assert_eq!(notice_with_lanes(&lanes, &folder, &session, Some(&local_lane), &agy_high), None);

        // Once another model answers (message count advances), KeptProgram is stale and handover happens again.
        session.use_model("local:demo-32b", BTreeMap::from([("lane".into(), "local".into()), ("server".into(), "http://localhost:8080/v1".into())])).unwrap();
        session.append_message(Said::user("Follow-up on local")).unwrap();
        assert_eq!(
            notice_with_lanes(&lanes, &folder, &session, Some(&local_lane), &agy_high).as_deref(),
            Some("Next message will send this chat to Antigravity. /new starts fresh.")
        );
    }

    #[test]
    fn switching_accounts_offline_lanes_or_custom_servers_hides_private_details() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("demo-repo");
        let mut session = make_session(dir.path(), "accounts");
        session.append_message(Said::user("Draft the outline")).unwrap();

        let lanes = vec![
            openai_lane("oai-1", "OpenAI A", "https://api.openai.com/v1", Some(LaneKeySource::Vault("slot-alpha".into()))),
            openai_lane("oai-2", "OpenAI B", "https://api.openai.com/v1", Some(LaneKeySource::Vault("slot-beta".into()))),
            openai_lane("lan-1", "Demo 32B", "http://192.168.1.20:8080/v1", None),
            openai_lane("fwd-1", "Demo on gpu-box", "http://127.0.0.1:8080/v1", None),
            vertex_lane("v-signin", "demo-project-a", None),
            vertex_lane("v-other", "demo-project-b", None),
            vertex_lane("v-service", "demo-project-a", Some(LaneKeySource::CredentialsFile("private-account.json".into()))),
            vertex_lane("v-service2", "demo-project-b", Some(LaneKeySource::CredentialsFile("second-account.json".into()))),
            vertex_lane("v-file", "demo-project-b", Some(LaneKeySource::KeyFile("private-key.txt".into()))),
            vertex_lane("v-key", "demo-project-a", Some(LaneKeySource::Vault("slot-vertex".into()))),
        ];

        let from_oai = Chosen { lane: "oai-1".into(), ..Chosen::default() };
        let to_oai = Chosen { lane: "oai-2".into(), ..Chosen::default() };
        let msg = notice_with_lanes(&lanes, &folder, &session, Some(&from_oai), &to_oai).unwrap();
        assert_eq!(msg, "Next message can send up to this whole chat to another OpenAI account. /new starts fresh.");
        assert!(!msg.contains("slot-"));

        let from_gpt = Chosen { account: "own_1".into(), ..Chosen::default() };
        let to_gpt = Chosen { account: "own_2".into(), ..Chosen::default() };
        let msg = notice_with_lanes(&lanes, &folder, &session, Some(&from_gpt), &to_gpt).unwrap();
        assert_eq!(msg, "Next message can send up to this whole chat to another ChatGPT account. /new starts fresh.");
        assert!(!msg.contains("own_"));

        let from_v = Chosen { lane: "v-signin".into(), ..Chosen::default() };
        let to_vkey = Chosen { lane: "v-key".into(), ..Chosen::default() };
        let msg = notice_with_lanes(&lanes, &folder, &session, Some(&from_v), &to_vkey).unwrap();
        assert_eq!(msg, "Next message can send up to this whole chat to Vertex AI (API key). /new starts fresh.");
        assert!(!msg.contains("demo-project") && !msg.contains("slot-"));

        let service = Chosen { lane: "v-service".into(), ..Chosen::default() };
        for (next, label) in [
            ("v-service2", "another Vertex AI service account"),
            ("v-file", "Vertex AI (API key)"),
            ("v-signin", "Vertex AI"),
        ] {
            let to = Chosen { lane: next.into(), ..Chosen::default() };
            let msg = notice_with_lanes(&lanes, &folder, &session, Some(&service), &to).unwrap();
            assert_eq!(msg, format!("Next message can send up to this whole chat to {label}. /new starts fresh."));
        }
        assert!(notice_with_lanes(&lanes, &folder, &session, Some(&service), &service).is_none());

        let to_vother = Chosen { lane: "v-other".into(), ..Chosen::default() };
        let msg = notice_with_lanes(&lanes, &folder, &session, Some(&from_v), &to_vother).unwrap();
        assert_eq!(msg, "Next message can send up to this whole chat to another Vertex AI project. /new starts fresh.");
        assert!(!msg.contains("demo-project"));

        // LAN/local lane never leaks its IP; forwarded loopback lane whose label names a place does not claim local.
        let from_agy = Chosen { program: "agy".into(), ..Chosen::default() };
        let to_lan = Chosen { lane: "lan-1".into(), ..Chosen::default() };
        let msg = notice_with_lanes(&lanes, &folder, &session, Some(&from_agy), &to_lan).unwrap();
        assert_eq!(msg, "Next message can send up to this whole chat to a local server. /new starts fresh.");
        assert!(!msg.contains("192.168") && !msg.contains("lan-1"));

        let to_fwd = Chosen { lane: "fwd-1".into(), ..Chosen::default() };
        let msg = notice_with_lanes(&lanes, &folder, &session, Some(&from_agy), &to_fwd).unwrap();
        assert_eq!(msg, "Next message can send up to this whole chat to another model server. /new starts fresh.");
        assert!(!msg.contains("gpu-box") && !msg.contains("127.0.0.1") && !msg.contains("fwd-1"));

        // Custom server never leaks userinfo, host, path, or query string; localhost.example.com stays remote.
        let from_local = Chosen { server: "http://127.0.0.1:8080/v1".into(), ..Chosen::default() };
        let to_custom = Chosen { server: "https://user:secret@models.example.com:8443/v1?token=xyz".into(), ..Chosen::default() };
        let msg = notice_with_lanes(&lanes, &folder, &session, Some(&from_local), &to_custom).unwrap();
        assert_eq!(msg, "Next message can send up to this whole chat to another model server. /new starts fresh.");
        assert!(!msg.contains("user") && !msg.contains("secret") && !msg.contains("example.com") && !msg.contains("token="));

        let to_fake_local = Chosen { server: "http://localhost.example.com:8080/v1".into(), ..Chosen::default() };
        let msg = notice_with_lanes(&lanes, &folder, &session, Some(&from_local), &to_fake_local).unwrap();
        assert_eq!(msg, "Next message can send up to this whole chat to another model server. /new starts fresh.");

        // A server can select a different account by query, even with no change of host.
        let a = Chosen { server: "https://models.example.com?team=a".into(), ..Chosen::default() };
        let b = Chosen { server: "https://models.example.com?team=b".into(), ..Chosen::default() };
        let changed = notice_with_lanes(&lanes, &folder, &session, Some(&a), &b).unwrap();
        assert!(!changed.contains("team=") && !changed.contains("example.com"));

        // Offline/disabled lane (absent from `lanes`) never leaks its lane ID and still matches its saved server.
        let offline_local = Chosen { lane: "removed-home".into(), server: "http://127.0.0.1:8080/v1".into(), ..Chosen::default() };
        assert_eq!(notice_with_lanes(&lanes, &folder, &session, Some(&offline_local), &from_local), None);

        let offline_unknown = Chosen { lane: "private-corp-lane".into(), ..Chosen::default() };
        let msg = notice_with_lanes(&lanes, &folder, &session, Some(&from_local), &offline_unknown).unwrap();
        assert_eq!(msg, "Next message can send up to this whole chat to another model. /new starts fresh.");
        assert!(!msg.contains("private-corp-lane"));

        // Offline Vertex API-key lane in session header stays distinct from Vertex sign-in.
        let mut v_session = make_session(dir.path(), "v-offline");
        v_session.use_model(
            "vertex:gemini-4-carbon",
            BTreeMap::from([("lane".into(), "gone-vkey".into()), ("sign_in".into(), BY_KEY.into())]),
        ).unwrap();
        v_session.append_message(Said::user("Check this")).unwrap();
        let msg = notice_with_lanes(&lanes, &folder, &v_session, None, &from_v).unwrap();
        assert_eq!(msg, "Next message can send up to this whole chat to Vertex AI. /new starts fresh.");
        assert!(!msg.contains("gone-vkey"));

        // Service-account Vertex lane stays distinct from both API key and personal sign-in without leaking paths or projects.
        let mut lanes_with_sa = lanes.clone();
        lanes_with_sa.push(vertex_lane(
            "v-sa",
            "demo-sa-proj",
            Some(LaneKeySource::CredentialsFile("~/private/sa.json".into())),
        ));
        let to_vsa = Chosen { lane: "v-sa".into(), ..Chosen::default() };
        let msg = notice_with_lanes(&lanes_with_sa, &folder, &session, Some(&to_vkey), &to_vsa).unwrap();
        assert_eq!(msg, "Next message can send up to this whole chat to Vertex AI (service account). /new starts fresh.");
        assert!(!msg.contains("sa.json") && !msg.contains("demo-sa-proj") && !msg.contains("v-sa"));

        let mut sa_session = make_session(dir.path(), "v-sa-offline");
        sa_session.use_model(
            "vertex:gemini-4-neon",
            BTreeMap::from([("lane".into(), "gone-vsa".into()), ("sign_in".into(), BY_SERVICE_ACCOUNT.into())]),
        ).unwrap();
        sa_session.append_message(Said::user("Check SA")).unwrap();
        let msg = notice_with_lanes(&lanes_with_sa, &folder, &sa_session, None, &to_vkey).unwrap();
        assert_eq!(msg, "Next message can send up to this whole chat to Vertex AI (API key). /new starts fresh.");
        assert!(!msg.contains("gone-vsa"));

        // Program -> different program.
        let to_claude = Chosen { program: "claude".into(), ..Chosen::default() };
        let msg = notice_with_lanes(&lanes, &folder, &session, Some(&from_agy), &to_claude).unwrap();
        assert_eq!(msg, "Next message will send this chat to Claude Code. /new starts fresh.");
    }
}
