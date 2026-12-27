//! Compiles `src/mac/ears.swift`, the speech engine of macOS 26, into the Mac app. Without the tools for
//! it the app is built all the same and keeps the older engine of macOS.
use std::path::PathBuf;
use std::process::Command;

const SWIFT: &str = "src/mac/ears.swift";
/// The same as `LSMinimumSystemVersion` of the app.
const OLDEST_MACOS: &str = "13.0";

fn main() {
    println!("cargo:rustc-check-cfg=cfg(ears)");
    println!("cargo:rerun-if-changed={SWIFT}");
    for name in ["DEVELOPER_DIR", "SDKROOT"] {
        println!("cargo:rerun-if-env-changed={name}");
    }
    if env("CARGO_CFG_TARGET_OS") != "macos" {
        return;
    }
    // For the linker. Before macOS 12 the libraries of Swift were no part of the system, and it
    // would look for them inside the app.
    println!("cargo:rustc-env=MACOSX_DEPLOYMENT_TARGET={OLDEST_MACOS}");
    match Tools::find() {
        Ok(tools) => {
            println!("cargo:rustc-cfg=ears");
            // A mistake in the file must not end in an app with the older engine.
            for folder in tools.compile().unwrap_or_else(|why| panic!("swiftc could not compile {SWIFT}: {why}")) {
                println!("cargo:rustc-link-search=native={}", folder.display());
            }
        }
        Err(why) => println!("cargo:warning=This Eva app gets the older speech engine of macOS. {why}"),
    }
}

/// From Xcode or its command line tools, whichever this Mac uses.
struct Tools {
    swiftc: PathBuf,
    sdk: PathBuf,
}

impl Tools {
    fn find() -> Result<Self, String> {
        let xcrun = |what: &str| said(Command::new("xcrun").args(["--sdk", "macosx"]).args(what.split(' ')));
        let version = xcrun("--show-sdk-version").map_err(|_| "The newer one needs Xcode 26 or its command line tools.")?;
        if version.split('.').next().and_then(|major| major.parse().ok()).unwrap_or(0) < 26 {
            return Err(format!("The newer one needs the macOS SDK 26, and this is {version}."));
        }
        let swiftc = xcrun("--find swiftc").map_err(|_| "The newer one needs swiftc.")?;
        Ok(Self { swiftc: swiftc.into(), sdk: xcrun("--show-sdk-path")?.into() })
    }

    /// Makes `libears.a`. The answer is where the linker finds it and the libraries it uses.
    fn compile(&self) -> Result<Vec<PathBuf>, String> {
        let arch = if env("CARGO_CFG_TARGET_ARCH") == "aarch64" { "arm64" } else { "x86_64" };
        let out = PathBuf::from(env("OUT_DIR"));
        said(Command::new(&self.swiftc)
            .args(["-O", "-swift-version", "5", "-parse-as-library", "-emit-library", "-static", "-module-name", "Ears"])
            .args(["-target", &format!("{arch}-apple-macos{OLDEST_MACOS}"), "-sdk"]).arg(&self.sdk)
            .arg(SWIFT).arg("-o").arg(out.join("libears.a")))?;
        let own = self.swiftc.ancestors().nth(2).map(|usr| usr.join("lib/swift/macosx"));
        Ok([Some(out), Some(self.sdk.join("usr/lib/swift")), own].into_iter().flatten().collect())
    }
}

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_default()
}

/// What a program writes, or the line that says why it failed.
fn said(command: &mut Command) -> Result<String, String> {
    let output = command.output().map_err(|why| why.to_string())?;
    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).trim().into());
    }
    let text = String::from_utf8_lossy(&output.stderr);
    Err(text.lines().find(|line| line.contains("error:")).or(text.lines().last()).unwrap_or("swiftc failed.").into())
}
