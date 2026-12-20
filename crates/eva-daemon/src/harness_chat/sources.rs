//! Discover skills the same way for the picker and a native turn. Never use
//! a name supplied by the browser to resolve a file.
use super::{expand_tilde, kit_skills_for_agent, CapabilityLevel, EvaConfig, Path, SkillSource};
use eva_harness::SkillRegistry;
use std::sync::Arc;

fn disk_skills(dirs: &[String]) -> SkillRegistry {
    let mut registry = SkillRegistry::default();
    for raw in dirs {
        let parent = expand_tilde(raw);
        // A configured location may be one skill or a library of skill folders.
        if parent.join("SKILL.md").is_file() {
            registry.add_dir(&parent);
            continue;
        }
        let Ok(entries) = std::fs::read_dir(parent) else {
            continue;
        };
        let mut children = entries
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .map(|e| e.path())
            .filter(|p| p.join("SKILL.md").is_file())
            .collect::<Vec<_>>();
        children.sort();
        for dir in children {
            registry.add_dir(&dir);
        }
    }
    registry
}

pub(crate) fn chat_skills(
    cfg: &EvaConfig,
    agent: &str,
    cap: CapabilityLevel,
    folder: &Path,
    limit: Option<&[String]>,
) -> Vec<SkillSource> {
    let mut skills = kit_skills_for_agent(cfg, agent, cap, folder);
    let disk = Arc::new(disk_skills(&cfg.connectors.skills_dirs));
    for meta in disk.skills() {
        // Keep the existing kit-before-disk precedence and the registry's
        // confinement checks for companion documents.
        if skills.iter().any(|s| s.name == meta.name) {
            continue;
        }
        let name = meta.name.clone();
        let reader = Arc::clone(&disk);
        skills.push(SkillSource::new(
            &meta.name,
            &meta.description,
            move |path| {
                reader
                    .read_file(&name, path, usize::MAX)
                    .map(|(body, _)| body)
            },
        ));
    }
    skills.retain(|s| {
        crate::chat_route::NativeScope::valid_skill(&s.name)
            && limit.is_none_or(|names| names.contains(&s.name))
    });
    skills
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn chat_skills_share_one_confined_inventory_and_allow_an_empty_filter() {
        let root = tempfile::tempdir().unwrap();
        let mut cfg = EvaConfig::default();
        cfg.connectors.skills_dirs.clear();
        for name in ["library/review", "standalone"] {
            let dir = root.path().join(name);
            std::fs::create_dir_all(&dir).unwrap();
            let label = dir.file_name().unwrap().to_str().unwrap();
            std::fs::write(
                dir.join("SKILL.md"),
                format!("---\nname: {label}\ndescription: Check files\n---\nTest instructions"),
            )
            .unwrap();
            cfg.connectors.skills_dirs.push(
                root.path()
                    .join(name.split('/').next().unwrap())
                    .to_string_lossy()
                    .to_string(),
            );
        }
        let get = |limit: Option<&[String]>| {
            chat_skills(
                &cfg,
                "eva",
                CapabilityLevel::Orchestrator,
                root.path(),
                limit,
            )
        };
        let all = get(None);
        assert!(all.iter().any(|s| s.name == "review"));
        assert!(all.iter().any(|s| s.name == "standalone"));
        assert!(get(Some(&[])).is_empty());
        let picked = get(Some(&["review".into(), "unlisted".into()]));
        assert_eq!(picked.len(), 1);
        assert!((picked[0].read)(None)
            .unwrap()
            .ends_with("Test instructions"));
        assert!((picked[0].read)(Some("../../standalone/SKILL.md")).is_err());
    }
}
