use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

const BIN_NAME: &str = "eva-evals";
const FILE_DESCRIPTION: &str = "Eva Evals - local harness evaluation runner";
const INTERNAL_NAME: &str = "eva-evals";
const ORIGINAL_FILENAME: &str = "eva-evals.exe";

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=CARGO_PKG_VERSION");
    list_long_tasks();

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    embed_windows_resources();
}

/// Every file in `tasks/long` is a built-in task. A new one needs no entry anywhere.
fn list_long_tasks() {
    println!("cargo:rerun-if-changed=tasks/long");
    let folder = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR set by Cargo"))
        .join("tasks")
        .join("long");
    let mut files: Vec<PathBuf> = fs::read_dir(&folder)
        .expect("read tasks/long")
        .map(|entry| entry.expect("read an entry of tasks/long").path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "toml"))
        .collect();
    files.sort();
    let entries: String = files
        .iter()
        .map(|path| {
            let name = path.file_name().expect("a file has a name").to_string_lossy();
            let path = path.to_str().expect("the path of the source folder is not UTF-8");
            format!("    ({name:?}, include_str!({path:?})),\n")
        })
        .collect();
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR set by Cargo"));
    fs::write(out_dir.join("long_tasks.rs"), format!("&[\n{entries}]\n")).expect("write long_tasks.rs");
}

fn parse_version_quad(version: &str) -> (u16, u16, u16, u16) {
    let core = version.split(['-', '+']).next().unwrap_or("0.0.0");
    let mut parts = core.split('.').map(|p| p.parse::<u16>().unwrap_or(0));
    let major = parts.next().unwrap_or(0);
    let minor = parts.next().unwrap_or(0);
    let patch = parts.next().unwrap_or(0);
    (major, minor, patch, 0)
}

fn rc_escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\"\"")
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn embed_windows_resources() {
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR set by Cargo"));
    let version = env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.0.0".to_string());
    let (maj, min, pat, rev) = parse_version_quad(&version);
    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    let target_arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();

    let manifest = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0" xmlns:asmv3="urn:schemas-microsoft-com:asm.v3">
  <assemblyIdentity version="{maj}.{min}.{pat}.{rev}" processorArchitecture="*" name="Eva.Agent.Workspace.{internal}" type="win32"/>
  <description>{desc}</description>
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security>
      <requestedPrivileges>
        <requestedExecutionLevel level="asInvoker" uiAccess="false"/>
      </requestedPrivileges>
    </security>
  </trustInfo>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <supportedOS Id="{{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}}"/>
      <supportedOS Id="{{1f676c76-80e1-4239-87bb-83d0f6d0da78}}"/>
    </application>
  </compatibility>
  <asmv3:application>
    <asmv3:windowsSettings>
      <activeCodePage xmlns="http://schemas.microsoft.com/SMI/2019/WindowsSettings">UTF-8</activeCodePage>
      <longPathAware xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">true</longPathAware>
    </asmv3:windowsSettings>
  </asmv3:application>
</assembly>
"#,
        internal = xml_escape(INTERNAL_NAME),
        desc = xml_escape(FILE_DESCRIPTION),
    );
    fs::write(out_dir.join("app.manifest"), manifest).expect("write app.manifest");

    let rc_content = format!(
        r#"1 24 "app.manifest"

1 VERSIONINFO
FILEVERSION {maj},{min},{pat},{rev}
PRODUCTVERSION {maj},{min},{pat},{rev}
FILEFLAGSMASK 0x3f
FILEFLAGS 0x0
FILEOS 0x40004
FILETYPE 0x1
FILESUBTYPE 0x0
BEGIN
    BLOCK "StringFileInfo"
    BEGIN
        BLOCK "040904B0"
        BEGIN
            VALUE "CompanyName", "Eva Agent Workspace\0"
            VALUE "FileDescription", "{desc}\0"
            VALUE "FileVersion", "{ver}\0"
            VALUE "InternalName", "{internal}\0"
            VALUE "LegalCopyright", "MIT License\0"
            VALUE "OriginalFilename", "{orig}\0"
            VALUE "ProductName", "Eva Agent Workspace\0"
            VALUE "ProductVersion", "{ver}\0"
        END
    END
    BLOCK "VarFileInfo"
    BEGIN
        VALUE "Translation", 0x0409, 1200
    END
END
"#,
        desc = rc_escape(FILE_DESCRIPTION),
        ver = rc_escape(&version),
        internal = rc_escape(INTERNAL_NAME),
        orig = rc_escape(ORIGINAL_FILENAME),
    );
    fs::write(out_dir.join("version.rc"), rc_content).expect("write version.rc");

    let (compiler, kind) = find_resource_compiler(&target_env, &target_arch)
        .expect("could not find Windows resource compiler (rc.exe, llvm-rc, or windres)");

    let mut cmd = Command::new(&compiler);
    cmd.current_dir(&out_dir);
    match kind {
        RcKind::MsvcRc => {
            cmd.args(["/nologo", "/fo", "version.res", "version.rc"]);
        }
        RcKind::LlvmRc => {
            cmd.args(["/fo", "version.res", "version.rc"]);
        }
        RcKind::Windres => {
            cmd.args(["-i", "version.rc", "-o", "version.res", "-O", "coff"]);
        }
    }

    let output = cmd
        .output()
        .unwrap_or_else(|e| panic!("failed to run resource compiler `{}`: {e}", compiler.display()));
    if !output.status.success() {
        panic!(
            "resource compiler `{}` failed ({}):\n{}\n{}",
            compiler.display(),
            output.status,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    let res_path = out_dir.join("version.res");
    assert!(
        res_path.is_file(),
        "resource compiler did not produce {}",
        res_path.display()
    );
    println!("cargo:rustc-link-arg-bin={BIN_NAME}={}", res_path.display());
}

#[derive(Clone, Copy)]
enum RcKind {
    MsvcRc,
    LlvmRc,
    Windres,
}

fn find_on_path(name: &str) -> Option<PathBuf> {
    let path_var = env::var_os("PATH")?;
    for dir in env::split_paths(&path_var) {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn version_key(name: &str) -> Vec<u64> {
    name.split('.').map(|p| p.parse::<u64>().unwrap_or(0)).collect()
}

fn find_windows_kit_rc(arch_dir: &str) -> Option<PathBuf> {
    let mut roots = Vec::new();
    for var in ["ProgramFiles(x86)", "ProgramFiles"] {
        if let Some(base) = env::var_os(var) {
            roots.push(PathBuf::from(base).join(r"Windows Kits\10\bin"));
        }
    }
    let mut candidates: Vec<(Vec<u64>, PathBuf)> = Vec::new();
    for root in roots {
        let Ok(entries) = fs::read_dir(&root) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let rc = path.join(arch_dir).join("rc.exe");
            if rc.is_file() {
                let key = entry
                    .file_name()
                    .to_str()
                    .map(version_key)
                    .unwrap_or_default();
                candidates.push((key, rc));
            }
        }
    }
    candidates.sort_by(|a, b| b.0.cmp(&a.0));
    candidates.into_iter().next().map(|(_, p)| p)
}

fn find_resource_compiler(target_env: &str, target_arch: &str) -> Option<(PathBuf, RcKind)> {
    let arch_dir = if target_arch == "aarch64" { "arm64" } else { "x64" };
    if target_env == "msvc" {
        if let Some(rc) = env::var_os("RC").map(PathBuf::from).filter(|p| p.is_file()) {
            return Some((rc, RcKind::MsvcRc));
        }
        if let Some(rc) = find_on_path("rc.exe") {
            return Some((rc, RcKind::MsvcRc));
        }
        if let Some(rc) = find_windows_kit_rc(arch_dir) {
            return Some((rc, RcKind::MsvcRc));
        }
        if let Some(rc) = find_on_path("llvm-rc.exe").or_else(|| find_on_path("llvm-rc")) {
            return Some((rc, RcKind::LlvmRc));
        }
        None
    } else {
        for name in [
            "windres.exe",
            "windres",
            "x86_64-w64-mingw32-windres",
            "x86_64-w64-mingw32-windres.exe",
        ] {
            if let Some(w) = find_on_path(name) {
                return Some((w, RcKind::Windres));
            }
        }
        if let Some(rc) = find_on_path("llvm-rc.exe").or_else(|| find_on_path("llvm-rc")) {
            return Some((rc, RcKind::LlvmRc));
        }
        None
    }
}
