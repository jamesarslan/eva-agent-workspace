//! Fill the package templates from the verified release files. The release page
//! offers these files directly, independently of any third-party registry.
use std::collections::BTreeMap;

const BREW: &str = include_str!("../../../deploy/packaging/eva.rb");
const SCOOP: &str = include_str!("../../../deploy/packaging/eva.json");
const WINGET: &str = include_str!("../../../deploy/packaging/winget-eva.yaml");

/// Only the exact version, platform and file type in the manifest can supply its digest.
pub fn render(sums: &str, repository: &str) -> Result<[(&'static str, String); 3], String> {
    let v = env!("CARGO_PKG_VERSION");
    let upstream = env!("CARGO_PKG_REPOSITORY");
    let part = |s: &str| {
        !matches!(s, "" | "." | "..")
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_'))
    };
    if !repository
        .split_once('/')
        .is_some_and(|(owner, name)| part(owner) && part(name))
    {
        return Err("Supply the release repository as owner/name.".into());
    }
    let mut files = BTreeMap::new();
    for line in sums.lines() {
        let (hash, name) = line.split_once("  ").ok_or("Malformed SHA256SUMS line.")?;
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) || !part(name) {
            return Err("Invalid digest or file name in SHA256SUMS.".into());
        }
        if files.insert(name, hash).is_some() {
            return Err(format!("Duplicate file in SHA256SUMS: {name}"));
        }
    }
    let fill = |text: &str, pairs: &[(&str, String)]| -> Result<String, String> {
        let text = text.replace("\r\n", "\n");
        if !text.contains(&format!("\"{v}\"")) && !text.contains(&format!("PackageVersion: {v}\n"))
        {
            return Err(format!("Update the package template to version {v}."));
        }
        let mut result = text.replace(upstream, &format!("https://github.com/{repository}"));
        for (key, name) in pairs {
            let hash = files
                .get(name.as_str())
                .ok_or_else(|| format!("Missing checksum for {name}."))?;
            let marker = format!("REPLACE_WITH_{key}_SHA256");
            if result.matches(&marker).count() != 1 {
                return Err(format!("Expected one digest field for {key}."));
            }
            result = result.replace(&marker, hash);
        }
        if result.contains("REPLACE_WITH_") {
            return Err("A package template still has an empty digest field.".into());
        }
        Ok(result)
    };
    let archive = |os, arch| crate::bundle_filename(v, os, arch);
    let mac_linux = [
        ("MACOS_AARCH64", archive("macos", "aarch64")),
        ("MACOS_X86_64", archive("macos", "x86_64")),
        ("LINUX_AARCH64", archive("linux", "aarch64")),
        ("LINUX_X86_64", archive("linux", "x86_64")),
    ];
    let portable = archive("windows", "x86_64");
    let setup = format!("Eva-{v}-windows-x86_64-setup.exe");
    if !SCOOP.contains(&format!("/v{v}/{portable}\""))
        || !WINGET
            .lines()
            .any(|line| line.ends_with(&format!("/v{v}/{setup}")))
    {
        return Err("A Windows package points to the wrong installer.".into());
    }
    Ok([
        ("eva.rb", fill(BREW, &mac_linux)?),
        ("eva.json", fill(SCOOP, &[("WINDOWS_X86_64", portable)])?),
        (
            "winget-eva.yaml",
            fill(WINGET, &[("WINDOWS_SETUP", setup)])?,
        ),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::sha256_hex;

    fn sample() -> String {
        let v = env!("CARGO_PKG_VERSION");
        [
            format!("eva-{v}-macos-aarch64.tar.gz"),
            format!("eva-{v}-macos-x86_64.tar.gz"),
            format!("eva-{v}-linux-aarch64.tar.gz"),
            format!("eva-{v}-linux-x86_64.tar.gz"),
            format!("eva-{v}-windows-x86_64.zip"),
            format!("Eva-{v}-windows-x86_64-setup.exe"),
        ]
        .iter()
        .map(|name| format!("{}  {name}\n", sha256_hex(name.as_bytes())))
        .collect()
    }

    #[test]
    fn each_download_uses_its_own_hash_and_the_publishing_repository() {
        let [(_, brew), (_, scoop), (_, winget)] = render(&sample(), "demo/agent").unwrap();
        let v = env!("CARGO_PKG_VERSION");
        for text in [&brew, &scoop, &winget] {
            assert!(text.contains("https://github.com/demo/agent/releases/download/"));
            assert!(text.contains("MIT"));
            assert!(!text.contains("REPLACE_WITH_"));
        }
        for pair in brew
            .lines()
            .collect::<Vec<_>>()
            .windows(2)
            .filter(|pair| pair[0].trim().starts_with("url "))
        {
            let name = pair[0]
                .rsplit('/')
                .next()
                .unwrap()
                .trim_end_matches('"')
                .replace("#{version}", v);
            assert!(pair[1].contains(&sha256_hex(name.as_bytes())));
        }
        assert_eq!(brew.matches("sha256 \"").count(), 4);
        let value: serde_json::Value = serde_json::from_str(&scoop).unwrap();
        let arch = &value["architecture"]["64bit"];
        assert_eq!(
            arch["hash"],
            sha256_hex(format!("eva-{v}-windows-x86_64.zip").as_bytes())
        );
        assert_eq!(arch["extract_dir"], format!("eva-{v}-windows-x86_64"));
        assert!(winget.contains(&sha256_hex(
            format!("Eva-{v}-windows-x86_64-setup.exe").as_bytes()
        )));
        assert!(!winget.contains("Example.Eva"));
    }

    #[test]
    fn incomplete_duplicate_malformed_or_wrong_release_input_is_rejected() {
        let good = sample();
        for bad in [
            good.lines().skip(1).collect::<Vec<_>>().join("\n"),
            format!("{good}{good}"),
            good.replacen(&good[..1], "z", 1),
            good.replace("-setup.exe", ".zip"),
            good.replace(env!("CARGO_PKG_VERSION"), "0.0.0"),
        ] {
            assert!(render(&bad, "demo/agent").is_err());
        }
        for bad in ["owner", "../agent", "demo/agent\n", "a/b/c"] {
            assert!(render(&good, bad).is_err());
        }
    }
}
