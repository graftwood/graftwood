//! The example deployment files (task 8.10, ADR 0062) are real: the
//! configurations are accepted by the real binaries, and the units and
//! manifests agree with the configurations and with how shutdown works.

mod common {
    #[path = "deploy_support.rs"]
    pub mod deploy_support;
}

use common::deploy_support::{Site, check_config, deploy_dir, packaging_dir};

const BIN: &str = env!("CARGO_BIN_EXE_graftwood-server");

fn read(relative: &str) -> String {
    std::fs::read_to_string(deploy_dir().join(relative))
        .unwrap_or_else(|e| panic!("{relative}: {e}"))
}

/// A number from `key = N` in a TOML file's text.
fn number(text: &str, key: &str) -> u64 {
    text.lines()
        .find_map(|l| {
            let l = l.trim();
            l.strip_prefix(key)
                .and_then(|r| r.trim_start().strip_prefix('='))
                .and_then(|r| r.split('#').next())
                .and_then(|r| r.trim().parse().ok())
        })
        .unwrap_or_else(|| panic!("no {key}"))
}

#[test]
fn the_production_example_is_a_valid_server_configuration() {
    let site = Site::new();
    let config = site.config("config/server.toml");
    let (ok, out) = check_config(BIN, &config, &[]);
    assert!(ok, "{out}");
    assert!(out.contains("valid"), "{out}");
}

#[test]
fn the_docker_example_is_a_valid_server_configuration() {
    let site = Site::new();
    let config = site.config("docker/server.toml");
    let (ok, out) = check_config(BIN, &config, &[("GRAFTWOOD_TOKEN", "a development token")]);
    assert!(ok, "{out}");
}

#[test]
fn a_server_example_without_its_files_is_refused_which_shows_the_check_is_real() {
    // Pointing the same example at files that are not there must fail, so a
    // pass above means something.
    let site = Site::new();
    let config = site.config("config/server.toml");
    std::fs::remove_file(site.dir.path().join("etc/tokens")).unwrap();
    let (ok, out) = check_config(BIN, &config, &[]);
    assert!(!ok, "{out}");
}

#[test]
fn the_systemd_units_are_hardened_and_wait_long_enough_to_stop() {
    let server_conf = read("config/server.toml");
    let cache_conf = read("config/cache.toml");
    let daemon_conf = read("config/daemon.toml");
    for (role, conf) in [
        ("server", &server_conf),
        ("cache", &cache_conf),
        ("daemon", &daemon_conf),
    ] {
        let unit = read(&format!("systemd/graftwood-{role}.service"));
        for needed in [
            "NoNewPrivileges=yes",
            "ProtectSystem=strict",
            "ProtectHome=yes",
            "PrivateTmp=yes",
            "RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6",
            "CapabilityBoundingSet=",
            "KillSignal=SIGTERM",
            "Restart=on-failure",
        ] {
            assert!(unit.contains(needed), "{role}: missing {needed}");
        }
        assert!(
            unit.contains(&format!(
                "/usr/bin/graftwood-{role} --config /etc/graftwood/{role}.toml check-config"
            )),
            "{role}: the configuration is checked before it starts"
        );
        // systemd must not SIGKILL during the drain and the grace period.
        let stop = number(&unit, "TimeoutStopSec");
        let delay = conf
            .lines()
            .find(|l| l.trim_start().starts_with("shutdown_delay_secs"))
            .map_or(0, |_| number(conf, "shutdown_delay_secs"));
        let grace = number(conf, "shutdown_grace_secs");
        assert!(
            stop >= delay + grace + 5,
            "{role}: TimeoutStopSec {stop} < {delay} + {grace} + margin"
        );
    }
    for name in ["backup", "maintenance"] {
        let service = read(&format!("systemd/graftwood-{name}.service"));
        assert!(service.contains("Type=oneshot") && service.contains("NoNewPrivileges=yes"));
        let timer = read(&format!("systemd/graftwood-{name}.timer"));
        assert!(timer.contains("OnCalendar=") && timer.contains("Persistent=true"));
    }
    // The maintenance job checks what it collected.
    let maintenance = read("systemd/graftwood-maintenance.service");
    assert!(maintenance.contains(" gc ") && maintenance.contains(" fsck "));
    assert!(read("systemd/graftwood-backup.service").contains(" backup "));
}

/// The YAML documents in a manifest, split on `---`.
fn documents(relative: &str) -> Vec<String> {
    read(relative)
        .split("\n---\n")
        .map(str::to_owned)
        .filter(|d| {
            d.lines()
                .any(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#'))
        })
        .collect()
}

#[test]
fn the_kubernetes_manifests_are_well_formed_and_agree_with_the_configuration() {
    let server_conf = read("config/server.toml");
    let grace =
        number(&server_conf, "shutdown_grace_secs") + number(&server_conf, "shutdown_delay_secs");
    for file in ["server", "cache", "daemon", "maintenance", "networkpolicy"] {
        let relative = format!("kubernetes/{file}.yaml");
        let text = read(&relative);
        assert!(
            !text.contains('\t'),
            "{relative}: tabs are not allowed in YAML"
        );
        for doc in documents(&relative) {
            for key in ["apiVersion:", "kind:", "metadata:", "name:"] {
                assert!(
                    doc.contains(key),
                    "{relative}: a document lacks {key}\n{doc}"
                );
            }
        }
        // Images are pinned to a version, never `latest`, and are ours or
        // a named utility.
        for line in text
            .lines()
            .filter(|l| l.trim_start().starts_with("image:"))
        {
            let image = line.split("image:").nth(1).unwrap().trim();
            assert!(
                image.contains(':') && !image.ends_with(":latest"),
                "{relative}: {image} is not pinned"
            );
        }
        // Probes use the endpoints that exist.
        for line in text.lines().filter(|l| l.contains("path: /")) {
            if let Some(path) = line
                .split("path: ")
                .nth(1)
                .and_then(|p| p.split([',', ' ', '}']).next())
            {
                assert!(
                    [
                        "/livez",
                        "/readyz",
                        "/metrics",
                        "/run/graftwood",
                        "/var/cache/graftwood"
                    ]
                    .contains(&path),
                    "{relative}: unknown path {path}"
                );
            }
        }
        // Every workload runs as a non-root user with no privileges.
        if text.contains("kind: StatefulSet")
            || text.contains("kind: Deployment")
            || text.contains("kind: DaemonSet")
            || text.contains("kind: CronJob")
        {
            for needed in [
                "runAsNonRoot: true",
                "allowPrivilegeEscalation: false",
                "readOnlyRootFilesystem: true",
                "RuntimeDefault",
            ] {
                assert!(text.contains(needed), "{relative}: missing {needed}");
            }
        }
    }
    // Kubernetes must wait for the drain and the grace period before killing.
    for file in ["server", "cache"] {
        let text = read(&format!("kubernetes/{file}.yaml"));
        let wait: u64 = text
            .lines()
            .find_map(|l| {
                l.trim()
                    .strip_prefix("terminationGracePeriodSeconds:")
                    .and_then(|v| v.trim().parse().ok())
            })
            .unwrap_or(0);
        assert!(
            wait >= grace + 5,
            "{file}: terminationGracePeriodSeconds {wait} < {grace} + margin"
        );
    }
    // The ports in the manifests are the ports in the configurations.
    let server = read("kubernetes/server.yaml");
    assert!(server.contains("containerPort: 7878") && server.contains("containerPort: 7879"));
    assert!(server_conf.contains("7878") && server_conf.contains("7879"));
    let cache = read("kubernetes/cache.yaml");
    assert!(cache.contains("containerPort: 7880") && cache.contains("containerPort: 7890"));
    assert!(server.contains("shutdown_delay_secs = 5"));
    // The configuration the manifest carries is itself accepted by the binary.
    let site = Site::new();
    let (ok, out) = check_config(
        BIN,
        &site.configmap("kubernetes/server.yaml", "server.toml"),
        &[],
    );
    assert!(ok, "the ConfigMap's server.toml: {out}");
    // Strict tiering is enforced on the network as well.
    let policy = read("kubernetes/networkpolicy.yaml");
    assert!(policy.contains("app: graftwood-daemon") && policy.contains("port: 7880"));
}

#[test]
fn the_compose_file_runs_the_server_image_hardened() {
    let compose = read("docker/compose.yaml");
    for needed in [
        "server:",
        "ghcr.io/graftwood/graftwood-server:",
        "healthcheck:",
        "no-new-privileges:true",
        "read_only: true",
        "GRAFTWOOD_TOKEN: ${GRAFTWOOD_TOKEN:?set GRAFTWOOD_TOKEN}",
        "server-data:/var/lib/graftwood",
        "stop_grace_period: 45s",
    ] {
        assert!(compose.contains(needed), "missing {needed}");
    }
    // ADR 0083: no cache or daemon images are published.
    assert!(!compose.contains("cache:"));
    assert!(!compose.contains("daemon:"));
    assert!(!compose.contains(":latest"));
}

#[test]
fn the_packaging_server_config_is_valid() {
    let site = Site::new();
    let (ok, out) = check_config(
        BIN,
        &site.config_at(&packaging_dir(), "config/server.toml"),
        &[],
    );
    assert!(ok, "{out}");
}

#[test]
fn the_packaging_units_and_launchd_plists_are_hardened() {
    for role in ["server", "cache", "daemon"] {
        let unit = std::fs::read_to_string(
            packaging_dir().join(format!("systemd/graftwood-{role}.service")),
        )
        .unwrap();
        for needed in [
            "NoNewPrivileges=yes",
            "ProtectSystem=strict",
            "ProtectHome=yes",
            "PrivateTmp=yes",
            "CapabilityBoundingSet=",
            "KillSignal=SIGTERM",
        ] {
            assert!(unit.contains(needed), "{role}: missing {needed}");
        }
        assert!(
            unit.contains(&format!(
                "/usr/bin/graftwood-{role} --config /etc/graftwood/{role}.toml check-config"
            )),
            "{role}: no check-config line"
        );
        let plist = std::fs::read_to_string(
            packaging_dir().join(format!("launchd/dev.graftwood.{role}.plist")),
        )
        .unwrap();
        for needed in [
            &format!("<string>dev.graftwood.{role}</string>")[..],
            "<key>RunAtLoad</key>",
            "<key>KeepAlive</key>",
            "<string>_graftwood</string>",
            &format!("/usr/local/bin/graftwood-{role}")[..],
            &format!("/usr/local/etc/graftwood/{role}.toml")[..],
        ] {
            assert!(plist.contains(needed), "{role}: plist missing {needed}");
        }
    }
}

#[test]
fn every_format_installs_man_pages_completions_and_licences() {
    let dir = packaging_dir();
    let client = std::fs::read_to_string(dir.join("nfpm/client.yaml")).unwrap();
    for needed in [
        "/usr/share/man/man1/gw.1.gz",
        "/usr/share/bash-completion/completions/gw",
        "/usr/share/zsh/site-functions/_gw",
        "/usr/share/fish/vendor_completions.d/gw.fish",
        "/usr/share/licenses/graftwood-client/LICENSE",
        "/usr/share/doc/graftwood-client/copyright",
        "skills/gw",
        "/usr/share/graftwood/skills/gw",
    ] {
        assert!(client.contains(needed), "nfpm client missing {needed}");
    }
    let pkg = std::fs::read_to_string(dir.join("macos/build-pkg.sh")).unwrap();
    for needed in [
        "gw.1.gz",
        "gw.bash",
        "_gw",
        "gw.fish",
        "/usr/local/share/doc/graftwood-client/LICENSE",
        "/usr/local/share/doc/graftwood-client/copyright",
        "skills/gw",
        "/usr/local/share/graftwood/skills/gw",
    ] {
        assert!(pkg.contains(needed), "macOS installer missing {needed}");
    }
    for role in ["server", "cache", "daemon"] {
        let config = std::fs::read_to_string(dir.join(format!("nfpm/{role}.yaml"))).unwrap();
        for needed in [
            format!("/usr/share/man/man1/graftwood-{role}.1.gz"),
            format!("/usr/share/licenses/graftwood-{role}/LICENSE"),
            format!("/usr/share/doc/graftwood-{role}/copyright"),
        ] {
            assert!(config.contains(&needed), "nfpm {role} missing {needed}");
        }
        assert!(pkg.contains("graftwood-$role.1.gz"));
        assert!(pkg.contains("usr/local/share/doc/graftwood-$role"));
    }
}

#[test]
fn the_release_workflow_dry_runs_unsigned_packages_on_pull_requests() {
    let workflow = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../.github/workflows/release.yml"),
    )
    .unwrap();
    assert!(workflow.contains("pull_request:"));
    for job in ["package-linux", "package-macos"] {
        let start = workflow
            .find(&format!("  {job}:"))
            .unwrap_or_else(|| panic!("no {job} job"));
        let rest = &workflow[start..];
        let end = rest
            .find("\n  release-linux:")
            .or_else(|| rest.find("\n  release-macos:"))
            .or_else(|| rest.find("\n  publish-release:"))
            .unwrap();
        let block = &rest[..end];
        assert!(
            block.contains("!startsWith(github.ref, 'refs/tags/v')"),
            "{job}"
        );
        assert!(!block.contains("secrets."), "{job} must not use secrets");
        assert!(
            !block.contains("environment:"),
            "{job} must not need approval"
        );
    }
}

#[test]
fn every_workflow_action_is_pinned_to_a_commit() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.github/workflows");
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|e| e.to_str()) != Some("yml") {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        for line in text.lines() {
            let Some(rest) = line.trim().strip_prefix("uses: ") else {
                continue;
            };
            let (_, reference) = rest
                .rsplit_once('@')
                .unwrap_or_else(|| panic!("{}: {line}", path.display()));
            assert_eq!(
                reference.len(),
                40,
                "{}: {reference} is not a commit SHA",
                path.display()
            );
            assert!(
                reference.chars().all(|c| c.is_ascii_hexdigit()),
                "{}: {reference} is not a commit SHA",
                path.display()
            );
        }
    }
}

#[test]
fn the_release_workflow_gates_and_attests() {
    let workflow = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../.github/workflows/release.yml"),
    )
    .unwrap();
    for needed in [
        "EmbarkStudios/cargo-deny-action@",
        "anchore/sbom-action@",
        "actions/attest-build-provenance@",
        "subject-path: release/*",
        "needs: [release-linux, release-macos, deny, image]",
        "aquasecurity/trivy-action@",
        "sigstore/cosign-installer@",
        "cosign sign --yes",
        "cosign attest --yes",
    ] {
        assert!(
            workflow.contains(needed),
            "release workflow missing {needed}"
        );
    }
}

#[test]
fn the_container_workflow_builds_multi_architecture_without_pushing_on_prs() {
    let text = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../.github/workflows/container.yml"),
    )
    .unwrap();
    assert!(text.contains("pull_request:"));
    assert!(text.contains("platforms: linux/amd64,linux/arm64"));
    assert!(text.contains("push: false"));
    assert!(text.contains("docker/setup-buildx-action@"));
    assert!(text.contains("docker/build-push-action@"));
    assert!(text.contains("test-container.sh"));
    let release = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../.github/workflows/release.yml"),
    )
    .unwrap();
    assert!(release.contains("name: publish the server image"));
    assert!(release.contains("packages: write"));
    assert!(release.contains("ghcr.io/graftwood/graftwood-server:latest"));
}
