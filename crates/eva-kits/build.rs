use std::env;
use std::fs;
use std::path::{Path, PathBuf};

fn emit_rerun(path: &Path) {
    println!("cargo:rerun-if-changed={}", path.display());
}

fn sorted_entries(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(rd) = fs::read_dir(dir) {
        for entry in rd.flatten() {
            let name = entry.file_name();
            let s = name.to_string_lossy();
            if s.starts_with('.') {
                continue;
            }
            out.push(entry.path());
        }
    }
    out.sort();
    out
}

fn rel_unix(base: &Path, path: &Path) -> String {
    let rel = path.strip_prefix(base).expect("path under base");
    rel.components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

fn collect_skill_files(skill_dir: &Path) -> Vec<(String, PathBuf)> {
    let mut files = Vec::new();
    for entry in sorted_entries(skill_dir) {
        if entry.is_dir() {
            emit_rerun(&entry);
            for inner in sorted_entries(&entry) {
                if inner.is_file() {
                    emit_rerun(&inner);
                    files.push((rel_unix(skill_dir, &inner), inner));
                }
            }
        } else if entry.is_file() {
            emit_rerun(&entry);
            files.push((rel_unix(skill_dir, &entry), entry));
        }
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    files
}

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let kits_dir = manifest_dir.join("kits");
    emit_rerun(&kits_dir);

    let mut code = String::new();
    code.push_str("#[allow(dead_code)]\n");
    code.push_str("pub(crate) struct BundledSkill {\n");
    code.push_str("    pub name: &'static str,\n");
    code.push_str("    pub files: &'static [(&'static str, &'static str)],\n");
    code.push_str("}\n\n");
    code.push_str("#[allow(dead_code)]\n");
    code.push_str("pub(crate) struct BundledKit {\n");
    code.push_str("    pub id: &'static str,\n");
    code.push_str("    pub kit_json: &'static str,\n");
    code.push_str("    pub agents_md: Option<&'static str>,\n");
    code.push_str("    pub skills: &'static [BundledSkill],\n");
    code.push_str("}\n\n");
    code.push_str("pub(crate) const BUNDLED_KITS: &[BundledKit] = &[\n");

    for kit_path in sorted_entries(&kits_dir) {
        if !kit_path.is_dir() {
            continue;
        }
        let kit_json = kit_path.join("kit.json");
        if !kit_json.is_file() {
            continue;
        }
        emit_rerun(&kit_path);
        emit_rerun(&kit_json);

        let kit_id = kit_path
            .file_name()
            .expect("kit dir name")
            .to_string_lossy()
            .into_owned();
        let kit_json_rel = rel_unix(&manifest_dir, &kit_json);

        let agents_path = kit_path.join("AGENTS.md");
        let agents_expr = if agents_path.is_file() {
            emit_rerun(&agents_path);
            let rel = rel_unix(&manifest_dir, &agents_path);
            format!("Some(include_str!(concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/{rel}\")))")
        } else {
            "None".to_string()
        };

        let skills_dir = kit_path.join("skills");
        let mut skill_entries = String::new();
        if skills_dir.is_dir() {
            emit_rerun(&skills_dir);
            for skill_path in sorted_entries(&skills_dir) {
                if !skill_path.is_dir() {
                    continue;
                }
                emit_rerun(&skill_path);
                let skill_name = skill_path
                    .file_name()
                    .expect("skill dir name")
                    .to_string_lossy()
                    .into_owned();
                let files = collect_skill_files(&skill_path);
                skill_entries.push_str("            BundledSkill {\n");
                skill_entries.push_str(&format!("                name: {skill_name:?},\n"));
                skill_entries.push_str("                files: &[\n");
                for (rel, full) in files {
                    let manifest_rel = rel_unix(&manifest_dir, &full);
                    skill_entries.push_str(&format!(
                        "                    ({rel:?}, include_str!(concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/{manifest_rel}\"))),\n"
                    ));
                }
                skill_entries.push_str("                ],\n");
                skill_entries.push_str("            },\n");
            }
        }

        code.push_str("    BundledKit {\n");
        code.push_str(&format!("        id: {kit_id:?},\n"));
        code.push_str(&format!(
            "        kit_json: include_str!(concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/{kit_json_rel}\")),\n"
        ));
        code.push_str(&format!("        agents_md: {agents_expr},\n"));
        code.push_str("        skills: &[\n");
        code.push_str(&skill_entries);
        code.push_str("        ],\n");
        code.push_str("    },\n");
    }

    code.push_str("];\n");

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    fs::write(out_dir.join("bundled_kits.rs"), code).expect("write bundled_kits.rs");
}
