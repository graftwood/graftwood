//! Checks the example deployment files against the real binaries. Shared by
//! the server, cache and daemon tests, which each run their own binary.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::Command;

/// The repository's `deploy` directory.
pub fn deploy_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../deploy")
        .canonicalize()
        .expect("the deploy directory")
}

/// The repository's `packaging` directory.
pub fn packaging_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../packaging")
        .canonicalize()
        .expect("the packaging directory")
}

/// A copy of an example configuration with its paths pointed at a scratch
/// directory holding what it names (a certificate, a token file, a policy),
/// so the binary can validate it as it would on a real host.
pub struct Site {
    pub dir: tempfile::TempDir,
}

impl Site {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let etc = dir.path().join("etc");
        std::fs::create_dir_all(etc.join("tls")).unwrap();
        let key = rcgen::generate_simple_self_signed(vec!["localhost".to_owned()]).unwrap();
        std::fs::write(etc.join("tls/tls.crt"), key.cert.pem()).unwrap();
        std::fs::write(etc.join("tls/ca.crt"), key.cert.pem()).unwrap();
        std::fs::write(etc.join("tls/tls.key"), key.signing_key.serialize_pem()).unwrap();
        graftwood_net::issue_to_file(
            &etc.join("tokens"),
            "probe",
            graftwood_net::Kind::Service,
            None,
        )
        .unwrap();
        std::fs::write(
            etc.join("policy.toml"),
            "[[rule]]\nwho = [\"*\"]\nallow = [\"read\"]\n",
        )
        .unwrap();
        // Kubernetes mounts the token file and policy under auth/.
        std::fs::create_dir_all(etc.join("auth")).unwrap();
        std::fs::copy(etc.join("tokens"), etc.join("auth/tokens")).unwrap();
        std::fs::copy(etc.join("policy.toml"), etc.join("auth/policy.toml")).unwrap();
        Self { dir }
    }

    /// The example at `relative` (under `deploy/`), rewritten to this site.
    pub fn config(&self, relative: &str) -> PathBuf {
        self.config_at(&deploy_dir(), relative)
    }

    /// A file at `relative` under `root`, rewritten to this site.
    pub fn config_at(&self, root: &Path, relative: &str) -> PathBuf {
        let text = std::fs::read_to_string(root.join(relative))
            .unwrap_or_else(|e| panic!("{relative}: {e}"));
        self.write(&relative.replace('/', "-"), &text)
    }

    /// The configuration a Kubernetes manifest carries in its ConfigMap under
    /// `key` (such as `server.toml`), rewritten to this site.
    pub fn configmap(&self, manifest: &str, key: &str) -> PathBuf {
        let yaml = std::fs::read_to_string(deploy_dir().join(manifest)).unwrap();
        let header = format!("  {key}: |");
        let mut lines = yaml.lines().skip_while(|l| *l != header);
        assert!(lines.next().is_some(), "{manifest} has no {key}");
        let body: Vec<&str> = lines
            .take_while(|l| l.starts_with("    ") || l.trim().is_empty())
            .map(|l| l.get(4..).unwrap_or(""))
            .collect();
        self.write(&format!("{key}-from-configmap"), &body.join("\n"))
    }

    fn write(&self, name: &str, text: &str) -> PathBuf {
        let root = self.dir.path().to_str().unwrap();
        let text = text
            .replace("/etc/graftwood/", &format!("{root}/etc/"))
            .replace("/var/lib/graftwood", &format!("{root}/lib"))
            .replace("/var/cache/graftwood", &format!("{root}/cache"))
            .replace("/run/graftwood/", &format!("{root}/run/"));
        let out = self.dir.path().join(name);
        std::fs::write(&out, text).unwrap();
        out
    }
}

/// Run `<binary> --config <config> check-config` and return (success, output).
pub fn check_config(binary: &str, config: &Path, env: &[(&str, &str)]) -> (bool, String) {
    let out = Command::new(binary)
        .env_clear()
        .envs(env.iter().copied())
        .arg("--config")
        .arg(config)
        .arg("check-config")
        .output()
        .unwrap();
    (
        out.status.success(),
        format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ),
    )
}
