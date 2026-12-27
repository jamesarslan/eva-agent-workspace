use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

const BIN_NAME: &str = "eva";
const FILE_DESCRIPTION: &str = "Eva CLI - local-first AI agent workspace";
const INTERNAL_NAME: &str = "eva";
const ORIGINAL_FILENAME: &str = "eva.exe";

#[cfg(feature = "full")]
const TRAY_BIN_NAME: &str = "eva-tray";
#[cfg(feature = "full")]
const TRAY_FILE_DESCRIPTION: &str = "Eva Tray - local-first AI agent workspace";
#[cfg(feature = "full")]
const TRAY_INTERNAL_NAME: &str = "eva-tray";
#[cfg(feature = "full")]
const TRAY_ORIGINAL_FILENAME: &str = "eva-tray.exe";

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=CARGO_PKG_VERSION");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    // Windows gives a program 1 MB of stack, and reading all the commands in an unoptimized build
    // needs more. Linux and macOS give 8 MB.
    match env::var("CARGO_CFG_TARGET_ENV").as_deref() {
        Ok("msvc") => println!("cargo:rustc-link-arg-bin={BIN_NAME}=/STACK:8388608"),
        _ => println!("cargo:rustc-link-arg-bin={BIN_NAME}=-Wl,--stack,8388608"),
    }
    embed_windows_resources();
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

    #[cfg(feature = "full")]
    embed_tray_windows_resources(&out_dir, &version, (maj, min, pat, rev), &compiler, kind);
}

#[cfg(feature = "full")]
fn embed_tray_windows_resources(
    out_dir: &PathBuf,
    version: &str,
    (maj, min, pat, rev): (u16, u16, u16, u16),
    compiler: &PathBuf,
    kind: RcKind,
) {
    let ico_bytes = build_eva_ico(&[16, 32, 48, 64]);
    fs::write(out_dir.join("eva-tray.ico"), ico_bytes).expect("write eva-tray.ico");

    let tray_manifest = format!(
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
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2, PerMonitor</dpiAwareness>
    </asmv3:windowsSettings>
  </asmv3:application>
</assembly>
"#,
        internal = xml_escape(TRAY_INTERNAL_NAME),
        desc = xml_escape(TRAY_FILE_DESCRIPTION),
    );
    fs::write(out_dir.join("eva-tray.manifest"), tray_manifest).expect("write eva-tray.manifest");

    let tray_rc = format!(
        r#"1 ICON "eva-tray.ico"
1 24 "eva-tray.manifest"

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
        desc = rc_escape(TRAY_FILE_DESCRIPTION),
        ver = rc_escape(version),
        internal = rc_escape(TRAY_INTERNAL_NAME),
        orig = rc_escape(TRAY_ORIGINAL_FILENAME),
    );
    fs::write(out_dir.join("eva-tray.rc"), tray_rc).expect("write eva-tray.rc");

    let mut cmd = Command::new(compiler);
    cmd.current_dir(out_dir);
    match kind {
        RcKind::MsvcRc => {
            cmd.args(["/nologo", "/fo", "eva-tray.res", "eva-tray.rc"]);
        }
        RcKind::LlvmRc => {
            cmd.args(["/fo", "eva-tray.res", "eva-tray.rc"]);
        }
        RcKind::Windres => {
            cmd.args(["-i", "eva-tray.rc", "-o", "eva-tray.res", "-O", "coff"]);
        }
    }

    let output = cmd
        .output()
        .unwrap_or_else(|e| panic!("failed to run resource compiler `{}`: {e}", compiler.display()));
    if !output.status.success() {
        panic!(
            "resource compiler `{}` failed for eva-tray ({}):\n{}\n{}",
            compiler.display(),
            output.status,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    let tray_res = out_dir.join("eva-tray.res");
    assert!(
        tray_res.is_file(),
        "resource compiler did not produce {}",
        tray_res.display()
    );
    println!("cargo:rustc-link-arg-bin={TRAY_BIN_NAME}={}", tray_res.display());
}

#[cfg(feature = "full")]
fn render_eva_bgra(size: usize) -> Vec<u8> {
    const BG: (f32, f32, f32) = (0x14 as f32, 0x1b as f32, 0x1e as f32);
    const RIM: (f32, f32, f32) = (0x24 as f32, 0x33 as f32, 0x3a as f32);
    const TEAL: (f32, f32, f32) = (0x4f as f32, 0xd1 as f32, 0xc5 as f32);
    const SPARK: (f32, f32, f32) = (0x81 as f32, 0xe6 as f32, 0xd9 as f32);

    fn sd_rounded_box(px: f32, py: f32, half: f32, radius: f32) -> f32 {
        let qx = px.abs() - (half - radius);
        let qy = py.abs() - (half - radius);
        (qx.max(0.0).hypot(qy.max(0.0))) - radius + qx.max(qy).min(0.0)
    }

    let mut out = vec![0u8; size * size * 4];
    let scale = 32.0 / size as f32;
    const SUB: usize = 4;
    let inv_samples = 1.0 / (SUB * SUB) as f32;

    for py in 0..size {
        for px in 0..size {
            let (mut sr, mut sg, mut sb, mut sa) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
            for sy in 0..SUB {
                for sx in 0..SUB {
                    let x = (px as f32 + (sx as f32 + 0.5) / SUB as f32) * scale;
                    let y = (py as f32 + (sy as f32 + 0.5) / SUB as f32) * scale;
                    let sd = sd_rounded_box(x - 16.0, y - 16.0, 15.0, 7.0);
                    if sd > 0.0 {
                        continue;
                    }
                    let sx_d = x - 24.0;
                    let sy_d = y - 8.2;
                    let is_spark = (sx_d.abs() + sy_d.abs()) <= 2.9 || sx_d.hypot(sy_d) <= 1.75;
                    let dx = x - 15.2;
                    let dy = y - 16.8;
                    let r = dx.hypot(dy);
                    let in_ring = (5.15..=8.65).contains(&r) && {
                        let a = dy.atan2(dx);
                        !(a > 0.14 && a < 0.86)
                    };
                    let in_bar = (15.1..=18.1).contains(&y)
                        && x >= 15.2 - 7.8
                        && x <= 15.2 + 8.55
                        && r <= 8.65;
                    let (cr, cg, cb) = if is_spark {
                        SPARK
                    } else if in_ring || in_bar {
                        TEAL
                    } else if sd > -1.25 {
                        RIM
                    } else {
                        BG
                    };
                    sr += cr;
                    sg += cg;
                    sb += cb;
                    sa += 1.0;
                }
            }
            if sa > 0.0 {
                let idx = (py * size + px) * 4;
                out[idx] = (sb / sa).round().clamp(0.0, 255.0) as u8;
                out[idx + 1] = (sg / sa).round().clamp(0.0, 255.0) as u8;
                out[idx + 2] = (sr / sa).round().clamp(0.0, 255.0) as u8;
                out[idx + 3] = (sa * inv_samples * 255.0).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    out
}

#[cfg(feature = "full")]
fn build_eva_ico(sizes: &[usize]) -> Vec<u8> {
    let mut images: Vec<(usize, Vec<u8>)> = Vec::with_capacity(sizes.len());
    for &s in sizes {
        let pixels = render_eva_bgra(s);
        let and_stride = s.div_ceil(32) * 4;
        let and_size = and_stride * s;
        let xor_size = s * s * 4;
        let mut dib = Vec::with_capacity(40 + xor_size + and_size);
        // BITMAPINFOHEADER (40 bytes)
        dib.extend_from_slice(&40u32.to_le_bytes()); // biSize
        dib.extend_from_slice(&(s as i32).to_le_bytes()); // biWidth
        dib.extend_from_slice(&((s * 2) as i32).to_le_bytes()); // biHeight (XOR + AND)
        dib.extend_from_slice(&1u16.to_le_bytes()); // biPlanes
        dib.extend_from_slice(&32u16.to_le_bytes()); // biBitCount
        dib.extend_from_slice(&0u32.to_le_bytes()); // biCompression = BI_RGB
        dib.extend_from_slice(&((xor_size + and_size) as u32).to_le_bytes()); // biSizeImage
        dib.extend_from_slice(&[0u8; 16]); // pels/meter + clrUsed + clrImportant

        // XOR bitmap (bottom-up BGRA)
        for y in (0..s).rev() {
            let row = &pixels[y * s * 4..(y + 1) * s * 4];
            dib.extend_from_slice(row);
        }
        // AND mask (bottom-up 1bpp: 1 = transparent where alpha == 0)
        for y in (0..s).rev() {
            let mut row = vec![0u8; and_stride];
            for x in 0..s {
                let alpha = pixels[(y * s + x) * 4 + 3];
                if alpha == 0 {
                    row[x / 8] |= 1 << (7 - (x % 8));
                }
            }
            dib.extend_from_slice(&row);
        }
        images.push((s, dib));
    }

    let mut ico = Vec::new();
    // ICONDIR (6 bytes)
    ico.extend_from_slice(&0u16.to_le_bytes());
    ico.extend_from_slice(&1u16.to_le_bytes());
    ico.extend_from_slice(&(images.len() as u16).to_le_bytes());

    let mut offset = 6 + images.len() * 16;
    for (s, dib) in &images {
        let dim = if *s >= 256 { 0u8 } else { *s as u8 };
        ico.push(dim); // bWidth
        ico.push(dim); // bHeight
        ico.push(0); // bColorCount
        ico.push(0); // bReserved
        ico.extend_from_slice(&1u16.to_le_bytes()); // wPlanes
        ico.extend_from_slice(&32u16.to_le_bytes()); // wBitCount
        ico.extend_from_slice(&(dib.len() as u32).to_le_bytes()); // dwBytesInRes
        ico.extend_from_slice(&(offset as u32).to_le_bytes()); // dwImageOffset
        offset += dib.len();
    }
    for (_, dib) in images {
        ico.extend_from_slice(&dib);
    }
    ico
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
