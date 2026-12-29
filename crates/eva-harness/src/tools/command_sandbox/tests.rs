use super::*;
use std::fs;

#[test]
fn rejects_broad_or_sensitive_grants_and_launcher_options() {
    let dir = tempfile::tempdir().unwrap();
    let top = dir.path().canonicalize().unwrap();
    let root = top.join("project");
    fs::create_dir(&root).unwrap();
    assert!(check_tree(&root).is_ok());
    assert!(check_tree(&std::env::temp_dir().canonicalize().unwrap()).is_err());
    assert!(prepare(&root, &top, "sh", &[]).is_err());
    assert!(prepare(&root, &root, "-p", &[]).is_err());
    fs::create_dir(root.join(".ssh")).unwrap();
    assert!(check_tree(&root).is_err());
    assert!(check_tree(&root.join(".ssh")).is_err());
}

#[cfg(unix)]
#[test]
fn refuses_links_and_special_files_even_after_startup() {
    let dir = tempfile::tempdir().unwrap();
    let top = dir.path().canonicalize().unwrap();
    let root = top.join("project");
    fs::create_dir(&root).unwrap();
    let outside = top.join("private");
    let link = root.join("link");
    fs::write(&outside, "outside").unwrap();
    std::os::unix::fs::symlink(&outside, &link).unwrap();
    assert!(check_tree(&root).is_err());
    fs::remove_file(&link).unwrap();
    fs::hard_link(&outside, &link).unwrap();
    assert!(check_tree(&root).is_err());
    fs::remove_file(&link).unwrap();
    let _pipe = std::os::unix::net::UnixListener::bind(&link).unwrap();
    assert!(check_tree(&root).is_err());
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn commands_run_tests_with_a_private_home_and_no_network_or_sibling_access() {
    use crate::{tools::RunCommandTool, Tool, ToolContext, Workspace};
    use std::sync::atomic::AtomicBool;

    let dir = tempfile::tempdir().unwrap();
    let top = dir.path().canonicalize().unwrap();
    let root = top.join("project");
    fs::create_dir_all(root.join(".git")).unwrap();
    fs::write(root.join(".git/config"), "metadata").unwrap();
    fs::write(top.join("private"), "outside").unwrap();
    fs::write(root.join("test_example.py"), "import unittest\nclass Test(unittest.TestCase):\n def test_total(self): self.assertEqual(4, 2+2)\n").unwrap();
    let workspace = Workspace::new(&root).unwrap().with_command_sandbox();
    #[cfg(target_os = "linux")]
    if workspace.is_err() {
        // Unprivileged namespaces may be disabled even with bwrap installed.
        assert!(validate(&root).is_err());
        return;
    }
    let workspace = workspace.unwrap();
    assert!(workspace.resolve_existing(".git/config").is_err());
    assert!(workspace.resolve_for_write(".git/config").is_err());
    let cancel = AtomicBool::new(false);
    let ctx = ToolContext::new(&workspace, &cancel);
    let shell = |line: &str| {
        RunCommandTool.run(
            serde_json::json!({"program":"sh", "args":["-c", line]}),
            &ctx,
        )
    };
    let result = shell("test -z \"$EVA_HOME$USERPROFILE\" && echo ok > \"$HOME/private\" && python3 -m unittest discover && echo yes > proof");
    assert!(!result.is_error, "{}", result.content);
    assert_eq!(fs::read_to_string(root.join("proof")).unwrap(), "yes\n");
    let temp = shell("echo ok > \"$TMPDIR/scratch\" && cat \"$TMPDIR/scratch\"");
    assert!(!temp.is_error, "{}", temp.content);
    assert!(shell("cat \"$TMPDIR/scratch\"").is_error);
    assert!(shell("cat ../private").is_error);
    assert!(shell("cat .git/config").is_error);
    assert!(shell("echo no > ../private").is_error);
    assert!(shell("cat \"$HOME/private\"").is_error);
    assert_eq!(fs::read_to_string(top.join("private")).unwrap(), "outside");
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    assert!(
        shell(&format!(
            "python3 -c 'import socket; socket.create_connection((\"127.0.0.1\",{port}), 1)'"
        ))
        .is_error
    );
    fs::write(root.join(".env"), "").unwrap();
    assert!(shell("touch forbidden").is_error);
    assert!(!root.join("forbidden").exists());
}
