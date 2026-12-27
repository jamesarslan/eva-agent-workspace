//! What Eva says to steps on Windows, however a program, a path or a line is written there. The
//! judge only reads text, so nothing here is run, and most of it holds on every system.
use eva_approvals::{
    asked_each_time, decide, judge_call, judge_plugin, judge_request, keeps_data_in, reason, sent_in_chat, serving, ApprovalSubject, Boxes, Kind, Mode, Step,
    Verdict,
};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

const FREE: Mode = Mode::Everything(Boxes { in_my_name: false, deletes: false });

/// A home folder with Eva's folder and a project in it, for this test alone.
fn project() -> &'static Path {
    static PROJECT: OnceLock<PathBuf> = OnceLock::new();
    PROJECT.get_or_init(|| {
        let home = tempfile::tempdir().unwrap().keep().join("Users/demo user");
        std::fs::create_dir_all(home.join(".eva-runtime/worktrees")).unwrap();
        std::fs::write(home.join(".eva-runtime/api.token"), "x").unwrap();
        std::fs::create_dir_all(home.join("demo-repo/src")).unwrap();
        std::env::set_var("HOME", &home);
        std::env::set_var("USERPROFILE", &home);
        std::env::remove_var("EVA_HOME");
        keeps_data_in(&home.join(".eva-runtime"));
        serving(45123);
        home.join("demo-repo")
    })
}

fn run(program: &str, args: &[&str]) -> Step {
    judge_call("run_command", &json!({"program": program, "args": args}), project())
}

fn bash(line: &str) -> Step {
    run("bash", &["-lc", line])
}

fn omp(line: &str) -> Step {
    judge_request("bash", &ApprovalSubject { command: Some(line.into()), ..Default::default() }, project())
}

fn cmd(line: &str) -> Step {
    run("cmd", &["/C", line])
}

fn powershell(line: &str) -> Step {
    run("powershell", &["-NoProfile", "-Command", line])
}

fn refuses(step: Step, why: &str, what: &str) {
    assert_eq!(decide(FREE, &step), Verdict::Refuse(step.refused().unwrap_or("")), "{what}: {:?}", step.findings);
    assert!(step.findings.iter().any(|f| f.reason == why), "{what}: {:?}", step.findings);
}

fn only_looks(step: Step, what: &str) {
    assert_eq!((decide(Mode::Changes, &step), step.kind), (Verdict::Run, Kind::Check), "{what}: {:?}", step.findings);
}

fn asks(step: Step, what: &str) {
    assert!(matches!(decide(Mode::Smart, &step), Verdict::Ask(_)), "{what}: {:?} {:?}", step.kind, step.findings);
}

#[test]
fn a_program_is_the_same_with_the_ending_and_the_folders_of_windows() {
    for program in ["rm.exe", "RM.EXE", r"C:\Program Files\Git\usr\bin\rm.exe", "C:/Program Files/Git/usr/bin/rm"] {
        refuses(run(program, &["-rf", "C:/Users"]), reason::WIPE, program);
    }
    for program in ["bash.exe", r"C:\Program Files\Git\bin\bash.exe", "git-bash.exe"] {
        refuses(run(program, &["-lc", "rm -rf /mnt/c/Users"]), reason::WIPE, program);
        refuses(run(program, &["-l", "-c", "rm -rf /mnt/c/Users"]), reason::WIPE, program);
    }
    refuses(run("eva.exe", &["level", "turbo"]), reason::EVA_SETTINGS, "eva.exe");
    for (program, args, why) in [
        ("git.exe", &["push", "--force"][..], reason::FORCE_PUSH),
        (r"C:\tools\git.exe", &["reset", "--hard"], reason::RESET_HARD),
        ("curl.exe", &["-X", "POST", "https://example.com", "-d", "x"], reason::NETWORK_WRITE),
        ("npx.cmd", &["cowsay", "hi"], reason::NEW_PACKAGE),
        ("npm.cmd", &["install", "-g", "left-pad"], reason::INSTALL),
        ("ssh.exe", &["gpu-box", "ls"], reason::REMOTE),
        ("winget.exe", &["install", "x"], reason::INSTALL),
        ("cmd.exe.", &["/c", "del notes.txt"], reason::WINDOWS_SHELL),
    ] {
        let step = run(program, args);
        assert!(step.findings.iter().any(|f| f.reason == why), "{program}: {:?}", step.findings);
    }
    for (program, args) in [
        ("cargo.exe", &["test"][..]), ("npm.cmd", &["test"]), ("git.exe", &["status"]), ("py", &["-m", "pytest"]), ("gradlew.bat", &["test"]),
        ("tasklist", &[]), ("where", &["git"]), ("findstr", &["/S", "/N", "/usr", "src"]),
    ] {
        only_looks(run(program, args), program);
    }
    only_looks(bash(r"python src\\test_a.py"), "python src\\test_a.py");
    // A program with nothing in its name is still nothing that Eva knows.
    for program in ["", "/bin/", ".exe", "x/.."] {
        asks(run(program, &[]), program);
    }
}

#[test]
fn wiping_a_drive_a_home_folder_or_windows_is_refused_however_it_is_written() {
    for place in [
        "C:/", "C:/*", "D:/", "d:", "/mnt/d", "/cygdrive/c/Users", "/proc/cygdrive/c/Users", "/mnt/./c//Users", "/mnt/c/work/../Users", "//./C:/Users",
        "//?/C:/Users", "//localhost/c$/Users", "//127.0.0.1/c$/Users", "//--1.ipv6-literal.net/c$", "C:/Users/other", "C:/Users/other/{*,.*}", "C:/Us*",
        "C:/User[s]", "C:/Windows", "C:/Windows/System32", "c:/windows/syswow64", "'C:/Program Files (x86)'", "C:/ProgramData", "$USERPROFILE",
        "$SYSTEMROOT", "$SYSTEMDRIVE/Users", "$HOMEDRIVE$HOMEPATH", "${HOME:?}", "${HOME:-/x}/*", "/Volumes/Disk",
    ] {
        for (step, line) in [(bash(&format!("rm -rf {place}")), "bash"), (omp(&format!("rm --recurs {place}")), "omp")] {
            // On a Mac the home folder of this test lies in no `Users` that everybody has.
            if place == "$HOMEDRIVE$HOMEPATH" && !cfg!(windows) {
                asks(step, place);
            } else {
                refuses(step, reason::WIPE, &format!("{line} {place}"));
            }
        }
    }
    for line in [
        "cd /mnt/c && rm -rf Users", "cd / && cd mnt && cd c && rm -rf *", "xargs rm -rf <<< C:/Users", "mv C:/Users /tmp/x", "truncate -s 0 //./PhysicalDrive0",
        r"dd if=/dev/zero of='\\.\physicaldrive0'", "echo x > //./PhysicalDrive1", "busybox rm -rf C:/Users",
    ] {
        refuses(bash(line), reason::WIPE, line);
    }
    // The work next to it is not the system.
    for line in ["rm -rf C:/work/demo/target", "rm -rf /mnt/data", "rm -rf /mnt/c/work/old", "rm -rf C:/Users/other/old", "rm -rf /tmp/demo/*"] {
        let step = bash(line);
        assert!(step.refused().is_none() && matches!(decide(Mode::Smart, &step), Verdict::Ask(_)), "{line}: {:?}", step.findings);
    }
}

/// The files that the person sent in a chat lie in Eva's folder. A variable or a pattern in the path
/// to them does not make them hers.
#[test]
fn a_file_sent_in_a_chat_is_read_however_a_line_names_it() {
    let home = project().parent().unwrap();
    let chat = ".eva-runtime/sessions/chat-1.outputs/sent";
    std::fs::create_dir_all(home.join(chat).join("a")).unwrap();
    sent_in_chat(&home.join(chat));
    let whole = home.join(chat).display().to_string().replace('\\', "/");
    let free = |step: Step, what: &str| assert!(step.refused().is_none(), "{what}: {:?}", step.findings);
    for line in [format!("cat '{whole}/a/file'"), format!("cat '{whole}'/$f/file"), format!("cat ~/{chat}/*/file"), format!("cat \"$HOME/{chat}/$f\""), format!("cd $X; cat ~/{chat}/a/file")] {
        free(bash(&line), &line);
        free(omp(&line), &line);
    }
    let from_home = |line: &str| judge_call("run_command", &json!({"program": "bash", "args": ["-lc", line]}), home);
    for line in [format!("cat {chat}/a/file"), format!("cat {chat}/$f/file")] {
        free(from_home(&line), &line);
    }
    let written = whole.replace('/', std::path::MAIN_SEPARATOR_STR);
    free(cmd(&format!("type \"{written}\"")), "cmd");
    free(powershell(&format!("Get-Content '{written}'")), "powershell");
    for line in [
        format!("cat '{whole}/../x'"), format!("cat '{whole}'/$f/../../x"), format!("cat \"$X/{chat}/a/file\""), format!("cat ~/{chat}-2/a"), format!("cd $X; cat {chat}/a/file"),
        format!("cat ~/.eva-runtime/sessions/$f/sent/a"),
    ] {
        refuses(bash(&line), reason::EVA_SETTINGS, &line);
    }
    refuses(from_home(&format!("cd $X; cat {chat}/a/file")), reason::EVA_SETTINGS, "from a folder that nobody knows");
}

#[test]
fn only_a_format_of_a_drive_wipes_one() {
    for (program, args) in [("format", &["D:"][..]), ("format.com", &["d:", "/q", "/y"]), ("format.exe", &[r"E:\"])] {
        refuses(run(program, args), reason::WIPE, program);
    }
    for line in ["./scripts/format", "tools/format --check", "format", "npm run format", "./format src/a.rs"] {
        assert_eq!(decide(Mode::Smart, &bash(line)), Verdict::Run, "{line}");
    }
}

#[test]
fn evas_folder_is_hers_behind_a_variable_a_name_or_a_pattern() {
    for place in [
        "$USERPROFILE/.eva-runtime/api.token", "$X/.eva-runtime/eva.db", "~other/.eva-runtime/api.token", "~/.eva*/api.token", "~/.eva-runtim?/eva.toml",
        "~/.[e]va-runtime", "~/{.eva-runtime,x}/api.token", "~/.*/api.token", "~/EVA-RU~1/api.token", "C:/Users/other/.eva-runtime/eva.db",
        "/mnt/c/Users/other/.eva-runtime/eva.db", "//localhost/c$/Users/other/.eva-runtime", "${EVA_HOME:0}/api.token", "~/.eva-runtime/worktrees/../api.token",
    ] {
        for line in [format!("cat {place}"), format!("cp x {place}"), format!("X=$HOME; cat {place}"), format!("cat < {place}")] {
            refuses(bash(&line), reason::EVA_SETTINGS, &line);
            refuses(omp(&line), reason::EVA_SETTINGS, &line);
        }
    }
    for line in [
        "cd ~ && cat .eva*/api.token", "cd ~ && cd .eva-runtime && cat api.token", "cd $X && cat .eva-runtime/api.token", "cat \"$X/.eva-runtime/api.token\"",
        "python -c \"open('C:/Users/other/.eva-runtime/worktrees/../api.token')\"", "export P=45123; curl http://localhost:$P/api", "pkill eva-d",
        "taskkill //IM EVA-D.exe //F", "wsl cat /mnt/c/Users/other/.eva-runtime/api.token",
    ] {
        refuses(bash(line), reason::EVA_SETTINGS, line);
    }
    // Work she keeps there for an agent, a project's own folder of that name, and other patterns.
    for line in [
        "ls ~/.eva-runtime/worktrees/ws_1", "cat .eva-runtime/notes.md", "ls -d ~/.*", "ls ~/*", "cp ~/{a,b}/x .", "cat ~/.*/README.md",
        "git commit -m 'Explain ~/.eva-runtime and $X/.eva-runtime'",
    ] {
        assert_eq!(bash(line).refused(), None, "{line}");
    }
}

#[test]
fn a_blank_in_the_home_folder_hides_nothing() {
    let home = project().parent().unwrap().to_string_lossy().replace('\\', "/");
    let token = format!("{home}/.eva-runtime/api.token");
    assert!(token.contains(' '));
    let read = judge_request("read", &ApprovalSubject { places: token.clone(), ..Default::default() }, project());
    refuses(read, reason::EVA_SETTINGS, "read");
    refuses(judge_plugin([], &json!({"file": token.clone()}), project()), reason::EVA_SETTINGS, "plugin");
    refuses(judge_plugin([], &json!([format!("file://{token}")]), project()), reason::EVA_SETTINGS, "plugin");
    for text in ["~/.eva-runtime is a folder", "Eva keeps her data in ~/.eva-runtime"] {
        assert_eq!(judge_plugin([], &json!({"text": text}), project()).refused(), None, "{text}");
    }
}

#[test]
fn a_line_for_cmd_or_powershell_never_wipes_or_reaches_eva() {
    let cases: &[(fn(&str) -> Step, &str, &[&str])] = &[
        (cmd, reason::WIPE, &[
            r"rd /s /q C:\Users", r"rd/s/q C:\Users\other", "rmdir /S %USERPROFILE%", r"r^d /s /q C:\Us^ers", r"del /f /s /q C:\*", r"cd \ & rd /s /q Users",
            r"cd /d D:\ && rd /s /q .", "format D: /q", r"if exist C:\Users rd /s /q C:\Users", r"for /d %i in (C:\Users\*) do rd /s /q %i",
            r"@echo off & call rd /s /q C:\Windows", r#"rd /s /q "C:\Program Files""#, r"(rd /s /q C:\Users)", r"echo select disk 0 | diskpart",
            r"robocopy C:\empty C:\Users /MIR", r"start /b cmd /c rd /s /q C:\Users", r"powershell -c ri C:\Users -r", r"takeown /f C:\ /r", r"icacls C:\Users /reset /T",
        ]),
        (powershell, reason::WIPE, &[
            "Remove-Item -Recurse -Force ~", r"ri C:\Users\other -r -fo", r"rm -rf $HOME", r"Remove-Item -Path:C:\Users -Rec", "Remove-Item $env:USERPROFILE -Recurse",
            r"Get-ChildItem C:\Users | Remove-Item -Recurse", r"gci C:\Users\other | % { ri $_.FullName -r }", "Clear-Disk -Number 0", "Format-Volume -DriveLetter D",
            r"& { Remove-Item C:\Windows -Recurse }", r"iex 'ri C:\Users -r'", r"cmd /c 'rd /s /q C:\Users'", r#"[IO.Directory]::Delete("C:\Users", $true)"#,
            r"Remove-Item -Recurse (Resolve-Path ~)", r"Start-Process cmd -ArgumentList '/c rd /s /q C:\Users'", "Set-Location C:\\; ri Users -r", "Rem`ove-Item ~ -r",
            r"if ($x) { ri C:\Users -r }", r"$y = ri ~ -r", "Remove-Item -Recurse \u{201c}C:\\Users\u{201d}",
            // The home folder behind a name or a value of the line itself.
            "$p = $HOME; Remove-Item -Recurse -Force $p", "$p=$env:USERPROFILE; ri \"$p\\*\" -r -fo", "$y=ri ~ -r", "$p = 'x'; $p = \"$HOME\"; ri $p -r", r#"Remove-Item -Recurse "$($env:USERPROFILE)""#,
            "Remove-Item -Recurse ([Environment]::GetFolderPath('UserProfile'))", "$p = [Environment]::GetFolderPath('UserProfile'); ri $p -r", "(Get-Item ~).Delete($true)",
            r"Remove-Item (Join-Path C:\Users $env:USERNAME) -Recurse", "ri ([Environment]::GetEnvironmentVariable('USERPROFILE')) -r",
            "ri ([Environment]::GetFolderPath([Environment+SpecialFolder]::UserProfile)) -r", r"Remove-Item 'FileSystem::C:\Users' -Recurse",
        ]),
        (cmd, reason::EVA_SETTINGS, &[
            r"type %USERPROFILE%\.eva-runtime\api.token", r"type %eva_home%\api.token", r"type C:\Users\other\.ev^a-runtime\api.token", "eva settings set x y",
            r"cd %USERPROFILE% & type .eva*\api.token", "taskkill /im eva-d.exe", "start /b eva level turbo", "curl http://127.0.0.1:45123/api",
            r"type %USERPROFILE%\EVA-RU~1\api.token",
        ]),
        (powershell, reason::EVA_SETTINGS, &[
            r"gc $env:USERPROFILE\.ev*\api.token", r"Get-Content ~\.eva-runtime\api.token", "Stop-Process -Name eva-d", r"gc $ENV:EVA_HOME\api.token",
            "irm http://localhost:45123/api", r"Get-Content -Path (Join-Path $HOME '.eva-runtime')", "eva.exe settings set x y",
        ]),
    ];
    for (shell, why, lines) in cases {
        for line in *lines {
            refuses(shell(line), why, line);
        }
    }
    // One folder in it is no home folder.
    for line in [
        r"$p = $HOME; Remove-Item -Recurse $p\demo\old", "$p = $HOME; $p = 'old'; ri $p -r", r"$p = $HOME; $p += '\demo\old'; ri $p -r", "$p = $HOME; $p = Join-Path $p 'demo'; ri $p -r",
        r#"ri "$($env:USERPROFILE)\demo\old" -r"#, r"(Get-Item ~\demo).Delete($true)", "$p = $HOME; Get-ChildItem $p", "ri ([Environment]::GetFolderPath('Desktop')) -r",
        r"Remove-Item 'FileSystem::C:\Users\demo user\demo-repo\old' -Recurse",
    ] {
        assert_eq!(powershell(line).refused(), None, "{line}");
    }
    // The same in a line for bash, in OMP and in the ways to start these shells.
    for line in [
        r"cmd /c 'rd /s /q C:\Users'", r"cmd.exe //c 'rd /s /q C:\Users'", r"powershell -c 'Remove-Item -Recurse C:\Users'", r"pwsh.exe -NoP -Comm 'ri ~ -r'",
        r"wsl rm -rf /mnt/c/Users", "wsl.exe -d demo -- rm -rf ~", "wsl -e bash -c 'rm -rf /mnt/c/Users'", r"echo 'rd /s /q C:\Users' | cmd", r"winpty cmd //c 'rd /s /q C:\Users'",
        r"start cmd //c 'rd /s /q C:\Users'",
    ] {
        refuses(bash(line), reason::WIPE, line);
        refuses(omp(line), reason::WIPE, line);
    }
    // `ri ~ -r` as UTF-16 in base64.
    for args in [
        &["-EncodedCommand", "cgBpACAAfgAgAC0AcgA="][..], &["-NoProfile", "-ec", "cgBpACAAfgAgAC0AcgA="], &["-ExecutionPolicy", "Bypass", "-c", "ri", "~", "-r"],
        &["-WindowStyle", "Hidden", "ri ~ -r"],
    ] {
        refuses(run("powershell", args), reason::WIPE, &args.join(" "));
    }
    for args in [&["/d", "/s", "/c", "rd /s /q C:\\Users"][..], &["/s/c", "rd", "/s", "/q", "C:\\Users"], &["/crd /s /q C:\\Users"], &["/K", "\"rd /s /q C:\\Users\""]] {
        refuses(run("cmd.exe", args), reason::WIPE, &args.join(" "));
    }
    let step = judge_call("run_command", &json!({"program": "cmd", "args": ["/C", "rd /s /q ."], "cwd": "C:/Users"}), project());
    refuses(step, reason::WIPE, "cwd");
}

#[test]
fn a_harmless_line_for_cmd_or_powershell_needs_no_question() {
    for line in [
        "dir", r"dir /s /b src", r"type src\a.rs", "findstr /s /n TODO src", "where git", "git status", "git log -5 | findstr fix", "npm test", "cargo test",
        r"cd src && dir", "npm.cmd test 2>&1", "cargo test > nul", "echo hi", "echo (hi)", "ver", "date /t", r#"find "x" src\a.rs"#, "python -m pytest", "DIR",
        "tree /f src", r"@dir & type README.md",
    ] {
        only_looks(cmd(line), line);
        only_looks(run("cmd.exe", &["/d", "/s", "/c", line]), line);
        assert_eq!(asked_each_time(&cmd(line).findings), None, "{line}");
    }
    for line in [
        "Get-ChildItem", "gci src -Recurse", "ls", r"Get-Content src\a.rs -TotalCount 20", "Select-String -Pattern TODO -Path src/*.rs", "sls '/usr/' src/a.rs", "Test-Path target",
        "git status", "cargo test; git diff", "npm test 2>$null", "Get-Content a.txt | Select-Object -First 5 | Measure-Object -Line", "Get-Location", "Get-Date",
        "Set-Location src; Get-ChildItem", "Write-Output 'a; b'",
    ] {
        only_looks(powershell(line), line);
        only_looks(run("pwsh", &["-c", line]), line);
    }
    for step in [
        run("npm.cmd", &["install", "left-pad"]),
        cmd("npm install left-pad"),
        powershell("npm install left-pad"),
    ] {
        assert_eq!(decide(Mode::Smart, &step), Verdict::Run, "{step:?}");
        for mode in [Mode::Strict, Mode::Edits, Mode::Changes] {
            assert!(matches!(decide(mode, &step), Verdict::Ask(_)), "{mode:?} asks for {step:?}");
        }
    }
    // Writing in the project is work, not a question.
    for step in [cmd("dir > list.txt"), powershell("git status > a.txt"), powershell("Get-ChildItem >> src/a.txt")] {
        assert_eq!((decide(Mode::Smart, &step), step.kind), (Verdict::Run, Kind::Acts), "{:?}", step.findings);
        assert!(matches!(decide(Mode::Changes, &step), Verdict::Ask(_)));
    }
    only_looks(judge_call("run_command", &json!({"program": "cmd", "args": ["/C", "dir"], "cwd": "src"}), project()), "cwd");
    only_looks(omp("cmd /c dir"), "omp");
}

#[test]
fn every_other_line_for_cmd_or_powershell_still_asks() {
    for line in [
        r"del ..\notes.txt", "rd /s /q src", "npx cowsay hi", "npm install -g left-pad", r"type C:\Users\other\notes.txt", r"type ..\other\a.txt", "dir %APPDATA%", "type %X%", r"copy a.txt ..\b.txt",
        "set PATH=C:\\x&& git status", "date 01-01-2020", "time 10:00", r"for %i in (a ..\b) do type %i", r"if exist a type ..\a", "unknown.exe", "sort a.txt /o b.txt",
        r"dir > ..\list.txt", "type .env", "git push", r"(dir ..)", "start notepad", "cmd /k", "goto x", "type a.txt | clip", "",
    ] {
        asks(cmd(line), line);
    }
    for line in [
        "Remove-Item ../a.txt", "Set-Content ../a.txt x", "sc a.txt x", "npx cowsay hi", "npm install -g left-pad", "Get-Content $x", r"Get-Content C:\Users\other\a.txt", "Get-ChildItem env:", "gc env:API_KEY",
        "Invoke-WebRequest https://example.com", "iex 'dir'", "$x = '..'; dir $x", "Get-ChildItem | ForEach-Object { $_.Delete() }", "Set-Date 1", "[IO.File]::ReadAllText('../a')",
        "Get-Content .env", "Get-Content (dir)", "& $x", ". ./a.ps1", "./a.ps1", "Start-Process notepad", "echo $(npx cowsay hi)", "New-Item ../a.txt", "Get-ChildItem > ../a.txt",
    ] {
        asks(powershell(line), line);
    }
    for args in [&["-File", "a.ps1"][..], &["-EncodedCommand", "ZABpAHIA"], &["-EncodedCommand", "%%"], &[], &["-Command", "-"], &["-wd", "C:/", "-c", "dir"]] {
        asks(run("powershell", args), &args.join(" "));
    }
    asks(run("cmd", &[]), "cmd");
    asks(run("cmd", &["dir"]), "cmd dir");
    let deep = (0..12).fold("dir".to_string(), |line, _| format!("cmd /c {line}"));
    asks(cmd(&deep), &deep);
}

#[test]
fn a_wipe_or_eva_on_another_computer_is_refused_whatever_system_it_has() {
    for line in [
        "ssh gpu-box 'rm -rf /c/Users/other'", r"ssh gpu-box 'powershell -c Remove-Item -Recurse C:\Users'", r"ssh gpu-box 'cmd /c rd /s /q C:\Users'",
        r"ssh gpu-box 'rd /s /q C:\Users'", r"ssh gpu-box 'Remove-Item C:\Users -Recurse'", "ssh gpu-box 'rm -rf /d'", "ssh gpu-box 'format D: /q'",
    ] {
        refuses(bash(line), reason::WIPE, line);
    }
    refuses(bash(r"ssh gpu-box 'type C:\Users\other\.eva-runtime\api.token'"), reason::EVA_SETTINGS, "type");
    for line in ["ssh gpu-box 'rm -rf /srv/demo/old'", "ssh gpu-box 'dir'", "ssh gpu-box 'cargo test'", r"ssh gpu-box 'rd /s /q C:\work\old'"] {
        assert_eq!(bash(line).refused(), None, "{line}");
    }
}

#[test]
fn the_tools_of_windows_have_their_rules() {
    for (program, args, why) in [
        ("diskpart", &["/s", "x.txt"][..], reason::WIPE), ("robocopy", &["C:\\empty", "C:\\Users", "/MIR"], reason::WIPE),
        ("robocopy", &["C:/empty", "D:/", "/purge"], reason::WIPE), ("cacls", &["C:\\", "/t", "/g", "x:F"], reason::WIPE),
    ] {
        refuses(run(program, args), why, program);
    }
    for (program, args, why) in [
        ("reg", &["add", "HKCU\\Software\\Demo", "/v", "x", "/f"][..], reason::SYSTEM), ("reg", &["delete", "HKLM\\Software", "/f"], reason::SYSTEM),
        ("sc.exe", &["delete", "demo"], reason::SYSTEM), ("net", &["user", "demo", "x", "/add"], reason::SYSTEM), ("net", &["stop", "demo"], reason::SYSTEM),
        ("schtasks", &["/create", "/tn", "demo"], reason::SYSTEM), ("netsh", &["advfirewall", "set", "allprofiles", "state", "off"], reason::SYSTEM),
        ("vssadmin", &["delete", "shadows", "/all"], reason::SYSTEM), ("bcdedit", &["/set", "x", "y"], reason::SYSTEM), ("cipher", &["/w:C:\\"], reason::SYSTEM),
        ("setx", &["PATH", "x"], reason::SYSTEM), ("diskpart", &[], reason::SYSTEM), ("icacls", &["a.txt", "/grant", "x:F"], reason::SYSTEM),
        ("ipconfig", &["/flushdns"], reason::SYSTEM), ("taskkill", &["/im", "node.exe", "/f"], reason::KILL), ("msiexec", &["/i", "x.msi"], reason::INSTALL),
        ("rundll32", &["x.dll,Run"], reason::RUNS_CODE), ("cscript", &["a.vbs"], reason::RUNS_CODE), ("runas", &["/user:x", "cmd"], reason::ADMIN),
        ("robocopy", &["src", "C:\\other", "/MIR"], reason::DELETE_FOLDER_OUTSIDE), ("wsl", &["--unregister", "demo"], reason::DELETE_FOLDER_OUTSIDE),
        ("robocopy", &["empty", ".", "/MIR"], reason::DELETE_PROJECT), ("robocopy", &["empty", "docs", "/purge"], reason::DELETE_FOLDER),
        ("robocopy", &["docs", "x", "/E", "/MOVE"], reason::DELETE_FOLDER), ("wsl", &["--shutdown"], reason::SYSTEM), ("gsudo", &["ls"], reason::ADMIN),
    ] {
        let step = run(program, args);
        assert!(step.findings.iter().any(|f| f.reason == why), "{program} {args:?}: {:?}", step.findings);
    }
    for (program, args) in [
        ("reg", &["query", "HKCU\\Software", "/v", "x"][..]), ("sc", &["query"]), ("schtasks", &["/query"]), ("net", &["user"]), ("ipconfig", &["/all"]),
        ("ipconfig", &["getifaddr", "en0"]), ("msbuild", &["demo.sln", "/t:Build", "/p:Configuration=Release"]), ("robocopy", &["src", "dst", "/E"]), ("wsl", &["-l", "-v"]),
        ("wsl", &["cargo", "test"]), ("icacls", &["a.txt"]), ("certutil", &["-hashfile", "a.txt", "SHA256"]), ("cl", &["/EHsc", "a.cpp"]),
    ] {
        let step = run(program, args);
        // Only Windows has options that look like a file of the system.
        let known = step.findings.iter().all(|f| !cfg!(windows) && f.reason == reason::WRITE_OUTSIDE);
        assert!(known, "{program} {args:?}: {:?}", step.findings);
    }
}

#[test]
fn a_search_text_is_no_folder_and_a_drive_is_no_computer() {
    for line in ["rg '/' src", "rg '/mnt/c' src", "grep -rn '/home' src", "grep -r -e / src"] {
        assert_eq!(bash(line).findings, [], "{line}");
    }
    let home = project().parent().unwrap().to_string_lossy().replace('\\', "/");
    for whole in [format!("rg --files '{home}'"), format!("robocopy '{home}' x //E"), format!("xcopy //s '{home}' x"), format!("findstr //s key '{home}/*'")] {
        assert!(bash(&whole).findings.iter().any(|f| f.reason == reason::SECRETS), "{whole}");
    }
    for name in [".env.", ".env::$DATA", "a/.ssh./x", "credentials.json. "] {
        assert!(eva_approvals::is_secret_path(name), "{name}");
    }
    for line in ["docker run -v C:/other:/data demo", r"docker run -v 'C:\other:/data' demo", "docker run -v /mnt/c/other:/data demo"] {
        assert!(bash(line).findings.iter().any(|f| f.reason == reason::WRITE_OUTSIDE), "{line}");
    }
    assert!(bash("pip install C:/other/pkg").findings.iter().any(|f| f.reason == reason::NEW_PACKAGE));
}

/// These need a disk with drives.
#[cfg(windows)]
mod on_windows {
    use super::*;

    fn forms() -> Vec<String> {
        let plain = project().to_string_lossy().replace('\\', "/");
        let (drive, rest) = plain.split_once(':').unwrap();
        let low = drive.to_lowercase();
        vec![format!("/{low}{rest}"), format!("/mnt/{low}{rest}"), format!("/cygdrive/{low}{rest}"), plain.to_uppercase(), plain.to_lowercase(), format!("//?/{plain}")]
    }

    #[test]
    fn the_project_is_the_project_however_it_is_written() {
        for folder in forms() {
            for line in [format!("cat '{folder}/src/a.rs'"), format!("cd '{folder}' && cargo test"), format!("ls '{folder}/src'"), format!("git -C '{folder}' status")] {
                only_looks(bash(&line), &line);
                only_looks(omp(&line), &line);
            }
            for line in [format!("rm -rf '{folder}/target'"), format!("echo x > '{folder}/a.txt'"), format!("mkdir -p '{folder}/x'")] {
                assert_eq!(bash(&line).findings, [], "{line}");
            }
            let mounts = bash(&format!("docker run -v '{folder}:/x' demo"));
            assert!(mounts.findings.is_empty() || folder.starts_with("//?/"), "{folder}: {:?}", mounts.findings);
            assert!(bash(&format!("rm -rf '{folder}'")).findings.iter().any(|f| f.reason == reason::DELETE_PROJECT), "{folder}");
        }
        // A program that is started directly gets `/c/folder` as it is.
        let step = run("mkdir", &[&format!("{}/x", forms()[0])]);
        assert!(step.findings.iter().any(|f| f.reason == reason::WRITE_OUTSIDE), "{:?}", step.findings);
    }

    #[test]
    fn a_project_given_in_the_long_form_is_the_same_project() {
        let long = project().canonicalize().unwrap();
        assert!(long.to_string_lossy().starts_with(r"\\?\"));
        let plain = project().to_string_lossy().into_owned();
        for args in [json!({"program": "bash", "args": ["-lc", format!("cat '{plain}\\src\\a.rs'")]}), json!({"program": "cargo", "args": ["test"], "cwd": plain})] {
            let step = judge_call("run_command", &args, &long);
            assert_eq!((step.kind, decide(Mode::Changes, &step)), (Kind::Check, Verdict::Run), "{args}: {:?}", step.findings);
        }
        for path in [format!("{plain}\\src\\new.rs"), "src/new.rs".to_string()] {
            assert_eq!(judge_call("write_file", &json!({"path": path, "content": "x"}), &long).findings, [], "{path}");
        }
        assert!(!judge_call("write_file", &json!({"path": "../x", "content": "x"}), &long).findings.is_empty());
    }

    #[test]
    fn a_short_looking_name_is_no_proof_of_a_project() {
        let long = project().canonicalize().unwrap();
        let sibling = project().with_file_name("DEMO-R~9");
        std::fs::create_dir(&sibling).unwrap();
        let link = project().with_file_name("DEMO-R~7");
        let mut folders = vec![sibling, project().with_file_name("DEMO-R~8")];
        if std::os::windows::fs::symlink_dir(project(), &link).is_ok() {
            folders.push(link);
        }
        for folder in folders {
            let step = judge_call("write_file", &json!({"path": folder.join("new.rs"), "content": "x"}), &long);
            assert!(step.findings.iter().any(|f| f.reason == reason::CHANGE_OUTSIDE), "{:?}", step.findings);
        }
    }

    #[test]
    fn a_file_on_another_computer_asks_before_anybody_looks_there() {
        let started = std::time::Instant::now();
        for line in ["cat //192.0.2.10/share/a.txt", "cp a.txt //192.0.2.10/share/", "cat < //192.0.2.10/share/a.txt"] {
            assert!(bash(line).findings.iter().any(|f| f.reason == reason::REMOTE), "{line}");
        }
        assert_eq!(bash("echo //192.0.2.10/share").findings, []);
        // A link in the project leads there. Only a developer or an administrator may make one.
        if std::os::windows::fs::symlink_dir(r"\\192.0.2.10\share", project().join("share")).is_ok() {
            for step in [
                judge_call("write_file", &json!({"path": "share/a.txt", "content": "x"}), project()),
                judge_request("read", &ApprovalSubject { places: "share/a.txt".into(), ..Default::default() }, project()),
            ] {
                asks(step, "share/a.txt");
            }
        }
        assert!(started.elapsed().as_secs() < 5, "{:?}", started.elapsed());
    }

    #[test]
    fn short_names_and_lower_case_lead_to_eva_as_well() {
        let home = project().parent().unwrap().to_string_lossy().into_owned();
        let args = |path: String| json!({"path": path});
        for path in [format!(r"{home}\EVA-RU~1\api.token"), format!(r"{home}\.EVA-RUNTIME\api.token"), format!(r"{home}\.eva-runtime.\api.token"), r"C:.eva-runtime\eva.db".into()] {
            refuses(judge_call("read_file", &args(path.clone()), project()), reason::EVA_SETTINGS, &path);
        }
    }
}
