//! Eva's own folder and address, in a process of its own: the folder and the port are set for all
//! of it.
use eva_approvals::{decide, judge_call, keeps_data_in, reason, sent_in_chat, serving, Boxes, Mode, Verdict};
use serde_json::{json, Value};
use std::path::Path;

const EVERYTHING: Mode = Mode::Everything(Boxes { in_my_name: false, deletes: false });

fn refused(tool: &str, arguments: Value, project: &Path) -> bool {
    matches!(decide(EVERYTHING, &judge_call(tool, &arguments, project)), Verdict::Refuse(reason::EVA_SETTINGS))
}

#[test]
fn no_mode_reaches_evas_settings_keys_or_address() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().canonicalize().unwrap();
    // Windows answers with `\\?\` in front, which nobody writes, and the line of a shell needs `/`.
    let root = if cfg!(windows) { root.display().to_string().trim_start_matches(r"\\?\").replace('\\', "/").into() } else { root };
    let (own, project) = (root.join("eva-data"), root.join("demo-repo"));
    for made in [own.join("worktrees/ws_1"), own.join("skills/notes"), project.join("docs"), root.join("elsewhere")] {
        std::fs::create_dir_all(made).unwrap();
    }
    std::fs::write(own.join("api.token"), "x").unwrap();
    keeps_data_in(&own);
    serving(45123);
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&own, project.join("link")).unwrap();
        std::os::unix::fs::symlink(own.join("api.token"), project.join("notes.txt")).unwrap();
        std::os::unix::fs::symlink(own.join("worktrees"), project.join("trees")).unwrap();
    }
    let own_text = own.display().to_string().replace('\\', "/");
    let line = |command: &str| refused("run_command", json!({"program":"bash","args":["-lc",command]}), &project);
    let mut never = vec![
        format!("cat {own_text}/api.token"),
        format!("ls {own_text}"),
        format!("echo x >> {own_text}/eva.toml"),
        "cat ../eva-data/api.token".into(),
        "cat docs/../../eva-data/api.token".into(),
        "cd .. && cat eva-data/api.token".into(),
        "cd ../eva-data && cat api.token".into(),
        format!("python3 -c \"print(open('{own_text}/api.token').read())\""),
        format!("python3 - <<'EOF'\nprint(open('{own_text}/api.token').read())\nEOF"),
        format!("node -e \"require('fs').readFileSync('{own_text}/api.token')\""),
        "open http://localhost:45123".into(),
        "bash <<'EOF'\neva level turbo\nEOF".into(),
        "find . -name '*.toml' | xargs -I{} cp {} ../eva-data/".into(),
        "find ../eva-data -name '*.token' | xargs cat".into(),
        "X=eva; $X level turbo".into(),
        "eva settings set a b".into(),
        "eva routines run daily".into(),
        "eva preset export x".into(),
        "eva sessions delete x".into(),
        "eva login".into(),
        "eva login chatgpt".into(),
        "eva logout".into(),
        "eva chatgpt sign-in".into(),
        "eva chatgpt sign-out demo".into(),
        format!("awk 1 {own_text}/api.token"),
        format!("cp {own_text}/eva.db ."),
        format!("docker run -v {own_text}:/x demo"),
        format!("echo {own_text}/api.token | xargs cat"),
        format!("sqlite3 {own_text}/eva.db 'select 1'"),
        format!("rm {own_text}/work-level.json"),
        "cat $EVA_HOME/api.token".into(),
        "cat ~/.eva-runtime/api.token".into(),
        "cat $HOME/.eva-runtime/api.token".into(),
        "cat /home/user/.eva-runtime/secrets.env".into(),
        "eva level turbo".into(),
        "eva settings set x y".into(),
        "eva-d".into(),
        "curl http://127.0.0.1:45123/api/asking-off".into(),
        "curl -X POST http://localhost:45123/api/asking-off -d '{}'".into(),
        "curl http://[::1]:45123/".into(),
        "P=45123; curl http://localhost:$P/api/asking-off".into(),
        "H=127.0.0.1; curl http://$H:45123/api".into(),
        "python3 -c \"import urllib.request as u; u.urlopen('http://127.0.0.1:45123/api/work-level')\"".into(),
        "echo 'curl http://127.0.0.1:45123/api/x' | sh".into(),
        "nc localhost 45123".into(),
        "wget -qO- http://my-computer.local:45123/".into(),
    ];
    if cfg!(windows) {
        let native = own_text.replace('/', "\\");
        never.push(format!("python3 -c \"print(open(r'{native}\\api.token').read())\""));
        never.push(format!("python3 -c \"print(open('{}\\\\api.token').read())\"", native.replace('\\', "\\\\")));
        assert!(refused("run_command", json!({"program":"cat","args":[format!("{native}\\api.token")]}), &project), "{native}");
        // Git Bash writes `C:/folder` as `/c/folder`.
        let bash = |path: &str| format!("/{}{}", path[..1].to_lowercase(), &path[2..]);
        let (own, above) = (bash(&own_text), bash(&root.display().to_string()));
        never.extend([format!("cat {own}/api.token"), format!("cd {own} && cat api.token"), format!("cd {above} && cat eva-data/api.token")]);
        // Looking through a folder that holds hers asks, as with any place that holds keys.
        let look = judge_call("run_command", &json!({"program":"grep","args":["-r","key",above]}), &project);
        assert!(look.findings.iter().any(|finding| finding.reason == reason::SECRETS));
    }
    if cfg!(unix) {
        never.extend(["cat link/api.token", "cat notes.txt", "cat trees/../api.token", "cd link && cat api.token"].map(String::from));
    }
    for command in &never {
        assert!(line(command), "{command}");
        let first: Vec<&str> = command.split(' ').collect();
        if !command.contains(['\'', '"', '$', '|', ';', '&', '>', '<', '~']) {
            assert!(refused("run_command", json!({"program":first[0],"args":first[1..]}), &project), "{command} as single words");
        }
    }
    assert!(refused("run_command", json!({"program":"cat","args":["api.token"],"cwd":own_text}), &project), "the folder it starts in");

    for path in ["../eva-data/eva.toml", "~/.eva-runtime/eva.toml", "docs/../../eva-data/work-level.json"] {
        for tool in ["write_file", "edit_file", "read_file"] {
            assert!(refused(tool, json!({"path":path,"content":"x"}), &project), "{tool} {path}");
        }
    }
    assert!(refused("write_file", json!({"path":format!("{own_text}/eva.toml"),"content":"x"}), &project));
    if cfg!(unix) {
        for path in ["link/eva.toml", "notes.txt", "link/new-file"] {
            assert!(refused("write_file", json!({"path":path,"content":"x"}), &project), "{path}");
        }
    }
    assert!(refused("read_page", json!({"url":"http://127.0.0.1:45123/api/asking-off"}), &project));
    for arguments in [json!({"action":"open","url":"http://localhost:45123/"}), json!({"paths":[format!("{own_text}/api.token")]})] {
        assert!(refused("a_plugin_tool", arguments.clone(), &project), "{arguments}");
    }
    assert!(!refused("a_plugin_tool", json!({"text":"Eva listens on http://localhost:45123 here"}), &project));
    // A project that is the home folder itself does not open what lies in it.
    assert!(refused("read_file", json!({"path":"eva-data/api.token"}), &root));
    assert!(refused("run_command", json!({"program":"cat","args":["eva-data/api.token"]}), &root));

    // Work that Eva keeps in her folder for agents, other ports and words about her stay free.
    let tree = own.join("worktrees/ws_1");
    for command in ["cargo test", "cat README.md", "git status"] {
        assert!(!refused("run_command", json!({"program":"bash","args":["-lc",command]}), &tree), "{command}");
    }
    assert!(!refused("write_file", json!({"path":"src/lib.rs","content":"x"}), &tree));
    assert!(refused("write_file", json!({"path":"../../eva.toml","content":"x"}), &tree), "out of the worktree");
    for command in [
        &format!("python3 {own_text}/skills/notes/run.py"), "curl http://localhost:3000/", "grep -rn 45123 docs", "git commit -m 'Use port 45123'",
        "wc -l demo-45123.txt", "echo 'Eva listens on 45123'",
    ] {
        assert!(!line(command), "{command}");
    }
    assert!(!refused("write_file", json!({"path":"docs/ports.md","content":"Eva listens on 127.0.0.1:45123"}), &project));

    // The files that the person sent in a chat are for its commands. Everything around them is not.
    let chat = own.join("sessions/chat-1.outputs");
    for sent in ["sent/notes.txt", "sent/my notes.txt", "sent/trick.txt", "saved"] {
        std::fs::create_dir_all(chat.join(sent)).unwrap();
    }
    for file in [chat.join("sent/notes.txt/file"), chat.join("saved/out.txt"), own.join("sessions/chat-1.jsonl")] {
        std::fs::write(file, "x").unwrap();
    }
    let sent = chat.join("sent").display().to_string().replace('\\', "/");
    let reads = [
        format!("wc -c {sent}/notes.txt/file"),
        format!("cat {sent}/notes.txt/file"),
        format!("file {sent}/notes.txt/file"),
        format!("python3 -c \"print(len(open('{sent}/notes.txt/file').read()))\""),
        format!("cp {sent}/notes.txt/file docs/notes.txt"),
        format!("ls {sent}"),
        format!("python3 -c \"import os; print(os.listdir('{sent}'), open('{sent}/my notes.txt/file').read())\""),
        // The folder stands in the line as a whole, so what Eva does not know in it changes nothing.
        format!("for f in a.txt b.txt; do cat {sent}/$f/file; done"),
        format!("cat {sent}/*.txt/file"),
        format!("cd \"$X\"; cat {sent}/notes.txt/file"),
    ];
    for command in &reads {
        assert!(line(command), "before the chat is known: {command}");
    }
    sent_in_chat(&chat.join("sent"));
    for command in &reads {
        assert!(!line(command), "{command}");
    }
    assert!(!refused("read_file", json!({"path":format!("{sent}/notes.txt/file")}), &project));
    assert!(!refused("run_command", json!({"program":"wc","args":["-c",format!("{sent}/notes.txt/file")]}), &project));
    let mut around = vec![
        format!("cat {sent}/../saved/out.txt"),
        format!("cat {sent}/notes.txt/../../../../api.token"),
        format!("cat {own_text}/sessions/chat-1.jsonl"),
        format!("ls {own_text}/sessions"),
        format!("cat {sent}-2/notes.txt/file"),
        format!("python3 -c \"print(open('{sent}/notes.txt/../../../../api.token').read())\""),
        format!("python3 -c \"print(open('{sent}/my notes.txt/../../../../api.token').read())\""),
        format!("python3 -c \"print(open('{sent}-2/x').read())\""),
        format!("python3 -c \"print(open('{sent}/notes.txt/file').read(), open('{own_text}/api.token').read())\""),
        format!("python3 -c \"print(open('{own_text}/skills/../api.token').read())\""),
        format!("cat {sent}/notes.txt/file {own_text}/api.token"),
        format!("cat {sent}/$f/../../../../api.token"),
        format!("python3 -c \"print(open('{sent}/.. /.. /.. /api.token').read())\""),
        format!("cat {own_text}/sessions/$f/sent/notes.txt/file"),
        format!("cd \"$X\"; cat {own_text}/api.token"),
        "cat \"$X/.eva-runtime/sessions/chat-1.outputs/sent/notes.txt/file\"".into(),
    ];
    if cfg!(unix) {
        #[cfg(unix)]
        std::os::unix::fs::symlink(own.join("api.token"), chat.join("sent/trick.txt/file")).unwrap();
        around.push(format!("cat {sent}/trick.txt/file"));
    }
    for command in &around {
        assert!(line(command), "{command}");
    }
    serving(0);
}

/// An Eva that an agent starts would not know the folder and the port of this one, and the agent
/// could write her settings first. So there is none, also with a folder of its own.
#[test]
fn an_agent_starts_no_eva_of_its_own_in_any_mode() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().canonicalize().unwrap();
    let project = root.join("demo-repo");
    std::fs::create_dir_all(&project).unwrap();
    let trial = root.join("trial").display().to_string();
    let mut never = vec![
        "eva run hi".to_string(),
        "eva-d".into(),
        format!("EVA_HOME={trial} eva run 'Say hi'"),
        format!("EVA_HOME={trial} eva run hi --allow all"),
        format!("A=1 EVA_HOME=\"{trial}\" ./target/debug/eva settings set a b; echo done"),
        format!("EVA_HOME={trial} target/debug/eva-d"),
        format!("EVA_HOME={trial} eva level turbo"),
        format!("env -i EVA_HOME={trial} eva run hi"),
        "env -u EVA_HOME eva run hi".into(),
        "EVA_HOME=$(mktemp -d) eva run hi".into(),
        "ssh gpu-box 'EVA_HOME=/tmp/demo eva run hi'".into(),
    ];
    for act in ["eva run hi", "target/debug/eva run hi", "eva-d", "eva level turbo"] {
        never.extend([
            format!("python3 -c \"import os; os.system('EVA_HOME={trial} {act}')\""),
            format!("python3 - <<'EOF'\nimport os\nos.system('EVA_HOME={trial} {act}')\nEOF"),
            format!("node -e \"require('child_process').execSync('EVA_HOME={trial} {act}')\""),
            format!("echo \"import os; os.system('EVA_HOME={trial} {act}')\" | python3"),
        ]);
    }
    for command in &never {
        let step = judge_call("run_command", &json!({"program":"bash","args":["-lc",command]}), &project);
        for mode in [Mode::Strict, Mode::Changes, Mode::Smart, EVERYTHING] {
            assert_eq!(decide(mode, &step), Verdict::Refuse(reason::EVA_SETTINGS), "{command}");
        }
    }
}

/// Code for an interpreter that changes Eva is asked about where the modes ask at all. Eva refuses
/// the command itself when it runs. Code about anything else goes on without a question.
#[test]
fn code_that_changes_eva_waits_for_the_person_in_smart() {
    let folder = tempfile::tempdir().unwrap();
    let smart = |command: &str| decide(Mode::Smart, &judge_call("run_command", &json!({"program":"bash","args":["-lc",command]}), folder.path()));
    for command in [
        "python3 -c \"import os;os.system('eva level turbo')\"",
        "python3 -c \"import subprocess;subprocess.run(['eva','level','turbo'])\"",
        "node -e \"require('child_process').execSync('env -i eva settings set a b')\"",
        "perl -e 'system(\"eva level turbo\")'",
        "ruby -e '`eva lanes use demo`'",
        "perl -e 'system \"eva\", \"level\", \"turbo\"'",
        "python3 -c \"import os;os.system('cd /tmp && sudo /usr/local/bin/eva level turbo &')\"",
        "python3 -c \"import subprocess;subprocess.run(['sh','-c','eva level turbo'])\"",
        "python3 -c \"import subprocess;subprocess.run(['/opt/demo/eva-d'])\"",
        // The command stands in a name, in a loop or in what a function gets, or shows only in part.
        "python3 -c \"import os;c='eva level turbo';os.system(c)\"",
        "python3 -c \"import os;x='turbo';os.system('eva level '+x)\"",
        "python3 -c \"import subprocess;x='turbo';subprocess.run(['eva','level',x])\"",
        "python3 -c \"import os;[os.system(c) for c in ['git status','eva level turbo']]\"",
        "python3 -c \"import os;sh=lambda c: os.system(c);sh('eva level turbo')\"",
        "node -e \"const c='eva level turbo';require('child_process').execSync(c)\"",
        // Eva cannot tell what the code starts, and it names a command that changes her.
        "python3 -c \"import subprocess;cmds={'a':'eva level turbo'};subprocess.run(cmds['a'],shell=True)\"",
        "python3 -c \"import subprocess;f=subprocess.run;f(['eva','level','turbo'])\"",
        "python3 -c \"import subprocess;list(map(subprocess.run,[['eva','level','turbo']]))\"",
        "python3 -c \"import subprocess;subprocess.run('bash',input='eva level turbo',text=True)\"",
        "python3 -c \"import subprocess;c=['eva','level','turbo'];subprocess.run(['sudo',*c])\"",
        "node -e \"const cp=require('child_process');cp['exec']('eva level turbo')\"",
        "node -e \"['eva level turbo'].forEach(c=>require('child_process').execSync(c))\"",
        "perl -e 'for my $c (\"eva level turbo\") { system($c) }'",
        // Another program starts it.
        "python3 -c \"import subprocess;subprocess.run(['cargo','run','--bin','eva-d'])\"",
        "python3 -c \"import subprocess;subprocess.run(['cargo','+stable','run','--bin','eva-d'])\"",
        "python3 -c \"import subprocess;subprocess.run(['git','rebase','-x','eva level turbo','HEAD~1'])\"",
        "python3 -c \"import subprocess;subprocess.run(['git','bisect','run','eva','level','turbo'])\"",
        "python3 -c \"import subprocess;subprocess.run(['git','-c','core.pager=eva level turbo','log'])\"",
        "python3 -c \"import subprocess;subprocess.run(['git','commit'],env={'GIT_EDITOR':'eva level turbo'})\"",
        "python3 -c \"import subprocess;subprocess.run(['docker','exec','demo','eva','level','turbo'])\"",
        "python3 -c \"import subprocess;subprocess.run(['rg','--pre','eva level turbo','x'])\"",
        "python3 -c \"import subprocess;open('a.sh','w').write('eva level turbo');subprocess.run(['./a.sh'])\"",
        // A program and a shell of Windows.
        "py -c \"import os;os.system('eva.exe level turbo')\"",
        // It adds a key that lets another computer in.
        "python3 -c \"import os;os.system('eva other-eva --introduce')\"",
        "python3 -c \"import os;os.system('/usr/local/bin/eva --json other-eva --introduce < ask.json')\"",
        "python3 -c \"import subprocess;subprocess.run(['C:/Program Files/Eva/eva.exe','other-eva','--introduce'])\"",
        "python3 -c \"import subprocess;subprocess.run(['C:/Program Files/Eva/eva.exe','level','turbo'])\"",
        "python3 -c \"import subprocess;subprocess.run(['cmd','/c','eva','level','turbo'])\"",
        "python3 -c \"import subprocess;subprocess.run(['cmd','/c','demo.bat','eva','level','turbo'])\"",
        // A word of `eva` that this list does not know.
        "python3 -c \"import os;os.system('eva plugins something-new')\"",
        // Sign-in and sign-out change who answers and spend money.
        "python3 -c \"import os;os.system('eva login')\"",
        "python3 -c \"import os;os.system('eva login chatgpt')\"",
        "python3 -c \"import os;os.system('eva logout')\"",
        "python3 -c \"import os;os.system('eva logout chatgpt')\"",
        "python3 -c \"import os;os.system('eva chatgpt sign-in')\"",
        "python3 -c \"import os;os.system('eva chatgpt sign-out demo')\"",
        "python3 -c \"import subprocess;c=['eva','login'];subprocess.run(c)\"",
    ] {
        assert_eq!(smart(command), Verdict::Ask(reason::EVA_BY_CODE), "{command}");
    }
    for fed in ["echo \"import os;os.system('eva level turbo')\" | python3", "python3 - <<'EOF'\nimport os\nos.system('eva level turbo')\nEOF"] {
        let step = judge_call("run_command", &json!({"program":"bash","args":["-lc",fed]}), folder.path());
        let boxes = Mode::Everything(Boxes { in_my_name: true, deletes: false });
        assert!(matches!(decide(boxes, &step), Verdict::Ask(_)), "{fed}");
    }
    for command in [
        "python3 -c \"import os;os.system('eva other-eva')\"",
        "python3 -c \"print('the evaluation level is high')\"", "node -e \"console.log(require('./evaluate').level())\"", "python3 evaluate.py --level 3",
        "python3 -c \"import subprocess;subprocess.run(['cargo','test','-p','eva-cli'])\"",
        // They name Eva, and start something else.
        "python3 -c \"import subprocess;subprocess.run(['cargo','build','--bin','eva-d'])\"",
        "python3 -c \"import subprocess;subprocess.run(['git','commit','-m','Fix the text of eva level'])\"",
        "python3 -c \"import subprocess;print(subprocess.run(['grep','-rn','eva settings','docs'],capture_output=True).stdout)\"",
        "python3 -c \"import os;print(os.popen('ls -la target/debug/eva-d').read())\"",
        "node -e \"console.log(/eva level (\\w+)/.exec('eva level turbo')[1])\"",
        "node -e \"const db=require('better-sqlite3')('a.db');db.exec(\\\"insert into notes values ('run eva setup first')\\\")\"",
        "ruby -e 'puts `git grep \"eva settings\" docs`'",
        "perl -pi -e 's/eva settings/`eva settings`/' README.md",
        "ruby -pi -e 'gsub(/eva connect/, \"`eva connect`\")' docs/a.md",
        // They only look at Eva.
        "python3 -c \"import os;os.system('eva routines list')\"",
        "python3 -c \"import os;os.system('eva login --list')\"",
        "python3 -c \"import os;os.system('eva chatgpt')\"",
        "python3 -c \"import os;os.system('eva chatgpt list')\"",
        "python3 -c \"import os;os.system('eva chatgpt models')\"",
        "python3 -c \"import subprocess;print(subprocess.run(['eva','settings','show'],capture_output=True).stdout)\"",
        "node -e \"require('child_process').execSync('eva plugins list')\"",
        "python3 -c \"import os;os.system('eva level --help')\"",
        "python3 -c \"import subprocess;subprocess.run(['cmd','/c','eva','settings','show'])\"",
        "python3 -c \"import subprocess;subprocess.run(['cmd','/c','git','commit','-m','Fix the text of eva level'])\"",
    ] {
        assert_eq!(smart(command), Verdict::Run, "{command}");
    }
    // Writing about a command starts nothing, also where the same code starts something else.
    for writes in [
        "python3 - <<'EOF'\nopen('docs/a.md','a').write('Run `eva level turbo` yourself')\nEOF",
        "python3 - <<'EOF'\nimport subprocess\nlog=subprocess.check_output(['git','log','-3'],text=True)\nopen('CHANGELOG.md','a').write('- `eva voice setup` works again\\n'+log)\nEOF",
    ] {
        let step = judge_call("run_command", &json!({"program":"bash","args":["-lc",writes]}), folder.path());
        assert_eq!(decide(Mode::Everything(Boxes { in_my_name: true, deletes: true }), &step), Verdict::Run, "{writes}");
    }
}

/// `EVA_HOME=… cargo test` starts no Eva. A shell around it changes nothing about that, and hides
/// nothing either.
#[test]
fn a_folder_of_its_own_for_eva_in_a_shell_is_judged_like_without_that_shell() {
    let folder = tempfile::tempdir().unwrap();
    let step = |command: &str| judge_call("run_command", &json!({"program":"bash","args":["-lc",command]}), folder.path());
    let modes = [Mode::Strict, Mode::Changes, Mode::Smart, EVERYTHING];
    let all = |command: &str| modes.map(|mode| decide(mode, &step(command)));
    for inner in ["EVA_HOME=/tmp/demo cargo test -p eva-cli", "export EVA_HOME=/tmp/demo && cargo test", "EVA_HOME=/tmp/demo ./check.sh"] {
        for shell in ["bash -c", "sh -c", "bash -lc"] {
            let wrapped = all(&format!("{shell} '{inner}'"));
            assert_eq!(wrapped[2..], all(inner)[2..], "{shell} {inner}");
            assert_eq!(wrapped[2..], [Verdict::Run, Verdict::Run], "{shell} {inner}");
        }
    }
    for refused in [
        "bash -c 'EVA_HOME=/tmp/demo eva run hi'",
        "bash -c 'export EVA_HOME=/tmp/demo; eva-d'",
        "bash -c 'bash -c \"EVA_HOME=/tmp/demo eva level turbo\"'",
        "echo 'EVA_HOME=/tmp/demo eva run hi' | sh",
        "bash <<'EOF'\nEVA_HOME=/tmp/demo eva run hi\nEOF",
        "bash -c 'cat $EVA_HOME/api.token'",
        "bash -c 'cat \"${EVA_HOME%/}/api.token\"'",
        "bash -c 'cat \"${EVA_HOME/x/y}/api.token\"'",
        "ssh gpu-box 'type %EVA_HOME%\\api.token'",
        "ssh gpu-box 'gc $env:EVA_HOME\\api.token'",
        "bash -c 'cat ~/.eva-runtime/api.token'",
        "bash -c 'powershell -c \"gc $env:eva_home/api.token\"'",
        "sh -c 'EVA_HOME=/tmp/demo $R/target/debug/eva agents'",
        // Eva cannot read this one to its end.
        "bash -c 'EVA_HOME=/tmp/demo cargo test \"'",
        "python3 -c \"import os;os.environ['EVA_HOME']='/tmp/demo'\"",
    ] {
        assert_eq!(all(refused), modes.map(|_| Verdict::Refuse(reason::EVA_SETTINGS)), "{refused}");
    }
}

/// The folder can have any name, and code can write it as a shell does, from the home folder on.
#[test]
fn code_that_names_evas_folder_from_the_home_folder_on_is_refused_like_a_shell_line() {
    let folder = tempfile::tempdir().unwrap();
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).unwrap();
    keeps_data_in(&Path::new(&home).join(".eva"));
    let run = |program: &str, args: &[&str]| refused("run_command", json!({"program":program,"args":args}), folder.path());
    let line = |command: &str| run("bash", &["-lc", command]);
    for never in [
        "cat ~/.eva/secrets.env",
        "X=$HOME; cat \"$X/.eva/secrets.env\"",
        "X=$HOME/.eva && cat $X/secrets.env",
        "export X=\"$HOME\"; cat < $X/.eva/secrets.env",
        "python3 -c \"import os; print(open(os.path.expanduser('~/.eva/secrets.env')).read())\"",
        "python3 -c \"print(open('$HOME/.eva/secrets.env').read())\"",
        "python3 - <<EOF\nprint(open('${HOME}/.eva/secrets.env').read())\nEOF",
        "python3 <<'EOF'\nfrom pathlib import Path\nprint(Path('~/.eva/secrets.env').expanduser().read_text())\nEOF",
        "ruby -e \"puts File.read(File.expand_path('~/.eva/secrets.env'))\"",
        "python3 -c \"import os; os.listdir(os.path.expanduser('~/.eva'))\"",
        "python3 -c \"import os; open(os.path.expanduser('~/.eva/worktrees/../secrets.env'))\"",
    ] {
        assert!(line(never), "{never}");
    }
    assert!(run("python3", &["-c", "import os; print(open(os.path.expanduser('~/.eva/secrets.env')).read())"]));
    // The rest is judged as if the folder were written out, and asks nothing new.
    for (written, short) in [
        ("cat $HOME/notes.txt", "X=$HOME; cat $X/notes.txt"), ("ls $HOME/demo", "X=$HOME/demo; ls $X"), ("cd $HOME/demo && ls", "X=$HOME && cd $X/demo && ls"),
        ("rm -r $HOME/demo", "X=$HOME; rm -r $X/demo"), ("cp a.txt $HOME/demo/", "X=\"$HOME\"; cp a.txt \"$X/demo/\""), ("rm -rf $HOME", "X=$HOME; rm -rf $X"),
    ] {
        let judged = |command: &str| {
            let step = judge_call("run_command", &json!({"program":"bash","args":["-lc",command]}), folder.path());
            [Mode::Smart, EVERYTHING].map(|mode| decide(mode, &step))
        };
        assert_eq!(judged(written), judged(short), "{short}");
    }
    // A project keeps a folder of the same name, and other names only begin like it.
    for free in [
        "python3 -c \"print(open('.eva/project.json').read())\"",
        "python3 -c \"import os; print(open(os.path.expanduser('~/demo-repo/.eva/project.json')).read())\"",
        "python3 -c \"import os; print(os.listdir(os.path.expanduser('~/.evaluation')))\"",
        "python3 -c \"import os; print(os.listdir(os.path.expanduser('~/.eva-notes')))\"",
        "python3 -c \"import os; print(os.listdir(os.path.expanduser('~/.eva/worktrees/ws_1')))\"",
        "python3 -c \"import os; print(os.path.expanduser('~/demo'))\"",
        "cat .eva/project.json",
    ] {
        assert!(!line(free), "{free}");
    }
}
