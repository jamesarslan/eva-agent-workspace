//! Which commands change Eva herself: her rules, settings, sign-ins, plugins, models or service. An
//! agent may not run them, however it came to them. Some write Eva's files without asking the
//! service, so the refusal is here as well as there.
use crate::{batteries::BatteriesAction, chatgpt_cmd::Action as ChatgptAction, lanes_cmd::LanesAction, mcp_cmd::McpAction, plugins_cmd::PluginsAction, settings_cmd::SettingsAction, Command};
#[cfg(feature = "full")]
use crate::{
    engines_cmd::EnginesAction, factory_cmd::FactoryAction, freehand_cmd::FreehandAction, models_cmd::ModelsAction, models_menu_cmd::MenuAction,
    packs_cmd::PacksAction, phone_cmd::PhoneAction, preset_cmd::PresetAction, project_cmd::ProjectAction, routines_cmd::RoutinesAction, serve_cmd::ServeAction,
    service_cmd::ServiceAction, setup_cmd::SetupAction, MachinesAction,
};

#[cfg(feature = "full")]
pub(crate) const REFUSED: &str = "Nothing was changed. This command changes Eva, and as far as Eva can see one of her agents started it. Only a person does that: open a terminal yourself, outside Eva’s page, and run it there. In a terminal of Eva’s page it works without tmux or screen.";

#[cfg(not(feature = "full"))]
pub(crate) const REFUSED: &str = "Nothing was changed. This command changes Eva, and one of her agents started it. Only a person does that: open a terminal yourself and run it there.";

/// Whether this command changes Eva. Every command is named, so that a new one has to be sorted.
/// `new_here` means that there is no Eva in this data folder yet.
pub(crate) fn changes_eva(command: &Command, new_here: bool) -> bool {
    #[cfg(not(feature = "full"))]
    let _ = new_here;
    match command {
        #[cfg(feature = "full")]
        // `eva try` and `eva open --start` set up an Eva of their own with this.
        Command::Setup(args) => match &args.action {
            None => !new_here && !args.dry_run,
            Some(SetupAction::Remove { dry_run, .. }) => !dry_run,
            // It shows the key. An agent that has it is known all the same.
            Some(SetupAction::Token { .. }) => false,
        },
        Command::Settings { action } => matches!(action, Some(SettingsAction::Set { .. } | SettingsAction::Unset { .. })),
        Command::Plugins { action } => !matches!(
            action,
            None | Some(PluginsAction::List | PluginsAction::Catalogue { .. } | PluginsAction::Tools { .. } | PluginsAction::Test { .. })
        ),
        Command::Batteries { action } => matches!(action, Some(BatteriesAction::Install { .. } | BatteriesAction::Remove { .. })),
        #[cfg(feature = "full")]
        Command::Packs { action } => matches!(action, Some(PacksAction::Setup { .. } | PacksAction::Remove { .. })),
        #[cfg(feature = "full")]
        Command::Service(args) => matches!(args.action, ServiceAction::Start | ServiceAction::Stop | ServiceAction::Restart),
        Command::Doctor { fix, dry_run, .. } => *fix && !dry_run,
        #[cfg(feature = "full")]
        Command::Engines { action } => matches!(action, Some(EnginesAction::Install { .. })),
        #[cfg(feature = "full")]
        Command::Factory { action } => {
            matches!(action, Some(FactoryAction::New(_) | FactoryAction::Import { .. } | FactoryAction::Remove { .. } | FactoryAction::Level(_)))
        }
        #[cfg(feature = "full")]
        Command::Models { action, .. } => matches!(
            action,
            Some(ModelsAction::Menu(MenuAction::On { .. } | MenuAction::Off { .. } | MenuAction::Add { .. } | MenuAction::Use { .. }))
        ),
        #[cfg(feature = "full")]
        Command::Serve(args) => matches!(args.action, Some(ServeAction::Key { .. } | ServeAction::Lan { .. })),
        Command::Login(args) => !args.list,
        Command::Logout(_) => true,
        Command::Chatgpt { action } => matches!(action, Some(ChatgptAction::SignIn { .. } | ChatgptAction::SignOut { .. })),
        Command::Lanes { action } => !matches!(action, None | Some(LanesAction::List { .. } | LanesAction::Default { id: None, clear: false })),
        #[cfg(feature = "full")]
        Command::Freehand { action } => !matches!(action, FreehandAction::Status(_)),
        Command::Mcp { action } => matches!(action, McpAction::Add(_) | McpAction::Remove { .. }),
        #[cfg(feature = "full")]
        Command::Machines { action: Some(MachinesAction::FreeWork(args)) } => args.changes(),
        #[cfg(feature = "full")]
        Command::Machines { action } => !matches!(
            action,
            None | Some(MachinesAction::List | MachinesAction::Check { .. } | MachinesAction::Forwards | MachinesAction::Agents { .. } | MachinesAction::Open { .. })
        ),
        #[cfg(feature = "full")]
        Command::Preset { action } => matches!(action, Some(PresetAction::Add { .. } | PresetAction::Import { apply: true, .. })),
        #[cfg(feature = "full")]
        Command::Project { action } => !matches!(action, None | Some(ProjectAction::PairedMemory | ProjectAction::List)),
        #[cfg(feature = "full")]
        Command::Routines { action } => !matches!(
            action,
            None | Some(RoutinesAction::List | RoutinesAction::Show { .. } | RoutinesAction::Runs { .. } | RoutinesAction::Run { .. } | RoutinesAction::Stop { .. })
        ),
        Command::Native { action } => !matches!(action, None | Some(crate::native_cmd::Action::List)),
        Command::Judge(args) => args.action.as_ref().is_some_and(crate::judge_cmd::JudgeAction::changes),
        Command::Trust(args) => args.action.as_ref().is_some_and(crate::trust_cmd::TrustAction::changes),
        // These say no themselves, in words of their own.
        Command::Level(_) => false,
        #[cfg(not(feature = "full"))]
        Command::Forget(_) => false,
        #[cfg(feature = "full")]
        Command::Phone(args) => matches!(args.action, Some(PhoneAction::Forget { .. })),
        #[cfg(feature = "full")]
        // Even a status request reads the current pairing state.
        Command::Messaging(_) => true,
        #[cfg(feature = "full")]
        Command::Voice(args) => args.changes(),
        #[cfg(feature = "full")]
        Command::Connect(_) | Command::Route(_) | Command::Accounts { .. } | Command::Agents { .. } | Command::Try(_) => false,
        // The service answers for these.
        #[cfg(feature = "full")]
        Command::Work { .. } | Command::Session { .. } => false,
        // It adds a key that lets another computer in.
        #[cfg(feature = "full")]
        Command::OtherEva { introduce, .. } => *introduce,
        #[cfg(feature = "full")]
        Command::Update(args) => cfg!(windows) && !args.check && args.source.is_none(),
        #[cfg(not(feature = "full"))]
        Command::Update(_) => false,
        Command::Stop { .. } => true,
        Command::Sessions { clean, .. } => *clean,
        Command::Sculta { .. } | Command::Import { .. } | Command::Kits { .. } | Command::History(_) | Command::Endpoints { .. } | Command::Run(_) | Command::Chat { .. } | Command::Resume { .. } | Command::Usage(_) | Command::Version => false,
        #[cfg(feature = "full")]
        Command::Open(_) | Command::Hardware | Command::Templates { .. } | Command::Hook { .. } | Command::Recommend { .. } | Command::Home | Command::Today | Command::Overview | Command::Look(_) | Command::Shortcut(_) => false,
    }
}

#[cfg(not(feature = "full"))]
#[cfg(test)]
mod tests {
    use clap::Parser;

    #[test]
    fn looking_at_eva_is_told_apart_from_changing_her() {
        let changes = |line: &str| super::changes_eva(&crate::Cli::try_parse_from(line.split(' ')).unwrap_or_else(|why| panic!("{line}: {why}")).command, false);
        for line in ["eva settings set a b", "eva plugins off github:demo search", "eva lanes off demo", "eva doctor --fix", "eva batteries install all", "eva mcp remove demo", "eva chatgpt sign-in", "eva chatgpt sign-out demo"] {
            assert!(changes(line), "{line}");
        }
        for line in [
            "eva settings", "eva plugins", "eva lanes", "eva doctor", "eva batteries",
            "eva sculta spec", "eva sculta build demo.sculta", "eva sculta build demo.sculta --replace",
            "eva run Hi", "eva history", "eva version", "eva chatgpt", "eva chatgpt models",
        ] {
            assert!(!changes(line), "{line}");
        }
    }
}

#[cfg(feature = "full")]
#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    const CHANGE: &[&str] = &[
        "eva messaging telegram", "eva messaging whatsapp", "eva messaging pair 12345678",
        "eva messaging projects 12345678", "eva messaging disconnect 12345678",
        "eva lanes default demo", "eva lanes default --clear",
        "eva settings set a b", "eva settings unset a", "eva plugins off github:demo search", "eva plugins enable github:demo codex", "eva lanes use demo", "eva lanes off demo", "eva setup --yes",
        "eva service stop", "eva doctor --fix", "eva machines remove gpu-box", "eva machines free-work on", "eva models on demo", "eva factory remove demo", "eva project remove demo",
        "eva other-eva --introduce", "eva --json other-eva --introduce", "eva machines pair gpu-box --yes", "eva machines connect-all --yes",
        "eva freehand setup", "eva packs setup research", "eva serve key", "eva preset import demo.toml --apply",
        "eva batteries install all", "eva batteries install sculta", "eva batteries remove all", "eva batteries remove sculta", "eva mcp remove demo",
        "eva judge off", "eva judge private on", "eva trust yes", "eva chatgpt sign-in", "eva chatgpt sign-out demo",
    ];

    /// Whether the mode Smart asks when code for an interpreter starts this command.
    fn asks_in_code(line: &str) -> bool {
        let call = serde_json::json!({ "program": "python3", "args": ["-c", format!("import os; os.system('{line}')")] });
        let step = eva_approvals::judge_call("run_command", &call, std::path::Path::new("/tmp/demo-repo"));
        eva_approvals::decide(eva_approvals::Mode::Smart, &step) == eva_approvals::Verdict::Ask(eva_approvals::reason::EVA_BY_CODE)
    }

    fn changes(line: &str) -> bool {
        let cli = crate::Cli::try_parse_from(line.split(' ')).unwrap_or_else(|why| panic!("{line}: {why}"));
        changes_eva(&cli.command, false)
    }

    #[test]
    fn looking_at_eva_is_told_apart_from_changing_her() {
        for line in CHANGE {
            assert!(changes(line), "{line}");
        }
        for line in [
            "eva today", "eva other-eva", "eva other-eva --open", "eva doctor", "eva doctor --fix --dry-run", "eva settings", "eva plugins", "eva plugins list", "eva lanes", "eva lanes list", "eva machines", "eva machines check gpu-box", "eva machines free-work",
            "eva models", "eva project list", "eva routines list", "eva service status", "eva mcp serve", "eva run Hi", "eva history", "eva setup --dry-run", "eva setup token --copy", "eva preset import demo.toml", "eva version", "eva batteries", "eva batteries try", "eva sculta spec", "eva sculta build demo.sculta", "eva sculta build demo.sculta --replace", "eva chatgpt", "eva chatgpt models",
        ] {
            assert!(!changes(line), "{line}");
        }
        for line in CHANGE {
            assert!(asks_in_code(line), "{line}");
        }
        let setup = crate::Cli::try_parse_from(["eva", "setup", "--yes"]).unwrap();
        assert!(!changes_eva(&setup.command, true), "the first setup of a new folder");
    }

    /// `eva-approvals` has a list of its own of what only looks at Eva. A new command has to be
    /// sorted there as well, and an old one cannot change its meaning unseen.
    #[test]
    fn code_may_look_at_eva_without_a_question_and_nothing_else() {
        use clap::CommandFactory;
        let all = crate::Cli::command();
        let mut free = Vec::new();
        for group in all.get_subcommands().filter(|group| group.get_name() != "help") {
            let name = group.get_name();
            if !asks_in_code(&format!("eva {name} something-new")) {
                free.push(name.to_string());
                continue;
            }
            free.extend(group.get_subcommands().map(|act| format!("{name} {}", act.get_name())).filter(|line| !asks_in_code(&format!("eva {line} demo"))));
        }
        let expected = "try, packs list, packs show, packs plan, service status, service logs, open, phone status, native list, judge last, trust show, trust list, doctor, hardware, \
            engines list, engines plan, engines check-updates, factory list, factory show, factory runs, import list, models list, models menu, \
            serve status, serve logs, chatgpt list, chatgpt models, lanes list, kits, templates, plugins list, plugins catalogue, plugins tools, plugins test, \
            batteries show, batteries try, sculta, freehand status, hook, history, machines list, machines check, machines forwards, machines agents, endpoints, recommend, \
            home, chat, today, overview, other-eva, routines list, routines show, routines runs, work, accounts list, accounts check, \
            session, preset list, preset export, project list, agents list, agents show, sessions, resume, settings show, \
            look, voice measure, usage, version";
        assert_eq!(free.join(", "), expected);
        assert!(asks_in_code("eva update"));
        assert!(!changes("eva update --check"));
        assert_eq!(changes("eva update"), cfg!(windows));
        // Starting another run from a script needs a question. A pack named run does not.
        for action in ["add example --primary main", "use example", "clear", "remove example"] {
            let cmd = format!("eva native {action}");
            assert!(changes(&cmd) && asks_in_code(&cmd), "{cmd}");
        }
        assert!(asks_in_code("eva run demo"));
        assert!(asks_in_code("eva run --yolo demo"));
        assert!(!asks_in_code("eva packs show run"));
    }

    #[test]
    fn project_show_voice_languages_phone_forget_and_models_use_add_change_eva() {
        for line in [
            "eva project show demo",
            "eva voice languages en de",
            "eva phone forget https://eva.example.com",
            "eva models use demo",
            "eva models add google gemini-4-neon",
        ] {
            assert!(changes(line), "{line}");
        }
        for line in [
            "eva voice languages",
            "eva phone status",
            "eva lanes default",
            "eva batteries show browser",
            "eva models get demo",
            "eva serve",
            "eva import chat export.zip abc",
            "eva shortcut",
        ] {
            assert!(!changes(line), "{line}");
        }
    }
}
