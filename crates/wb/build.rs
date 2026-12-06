fn main() {
    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if target_env == "msvc" {
        // Ensure debug builds on Windows have 8 MiB stack headroom matching Linux/macOS defaults.
        println!("cargo:rustc-link-arg=/STACK:8388608");
    }
}
