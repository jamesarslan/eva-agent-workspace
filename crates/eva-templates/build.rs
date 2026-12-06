use std::env;
use std::fs;
use std::path::{Path, PathBuf};

fn emit_rerun(path: &Path) {
    println!("cargo:rerun-if-changed={}", path.display());
}

fn sorted_toml_files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(rd) = fs::read_dir(dir) {
        for entry in rd.flatten() {
            let path = entry.path();
            if path.is_file() && path.extension().and_then(|s| s.to_str()) == Some("toml") {
                out.push(path);
            }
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

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let templates_dir = manifest_dir.join("templates");
    emit_rerun(&templates_dir);

    let mut code = String::new();
    code.push_str("#[allow(dead_code)]\n");
    code.push_str("pub(crate) struct BundledTemplate {\n");
    code.push_str("    pub file_name: &'static str,\n");
    code.push_str("    pub raw_toml: &'static str,\n");
    code.push_str("}\n\n");
    code.push_str("pub(crate) const BUNDLED_TEMPLATES: &[BundledTemplate] = &[\n");

    for path in sorted_toml_files(&templates_dir) {
        emit_rerun(&path);
        let file_name = path
            .file_name()
            .expect("template file name")
            .to_string_lossy()
            .into_owned();
        let rel = rel_unix(&manifest_dir, &path);
        code.push_str("    BundledTemplate {\n");
        code.push_str(&format!("        file_name: {file_name:?},\n"));
        code.push_str(&format!(
            "        raw_toml: include_str!(concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/{rel}\")),\n"
        ));
        code.push_str("    },\n");
    }

    code.push_str("];\n");

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    fs::write(out_dir.join("bundled_templates.rs"), code).expect("write bundled_templates.rs");
}
