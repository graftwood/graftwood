//! Stamps the version string with the commit and build date, when known.

use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=GRAFTWOOD_BUILD_COMMIT");
    println!("cargo:rerun-if-env-changed=GRAFTWOOD_BUILD_DATE");

    let commit = std::env::var("GRAFTWOOD_BUILD_COMMIT")
        .ok()
        .filter(|value| !value.is_empty())
        .or_else(|| {
            let manifest = std::env::var("CARGO_MANIFEST_DIR").ok()?;
            let output = Command::new("git")
                .args(["rev-parse", "--short=12", "HEAD"])
                .current_dir(manifest)
                .output()
                .ok()?;
            if !output.status.success() {
                return None;
            }
            let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
            (!text.is_empty()).then_some(text)
        })
        .unwrap_or_else(|| "unknown".to_string());
    let date = std::env::var("GRAFTWOOD_BUILD_DATE")
        .ok()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "unknown".to_string());
    let version = env!("CARGO_PKG_VERSION");
    println!("cargo:rustc-env=GRAFTWOOD_BUILD_COMMIT={commit}");
    println!("cargo:rustc-env=GRAFTWOOD_BUILD_DATE={date}");
    println!("cargo:rustc-env=GRAFTWOOD_VERSION_STRING={version} (commit {commit}, built {date})");
}
