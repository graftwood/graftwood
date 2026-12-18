//! The example daemon configurations are accepted by the real binary (task 8.10).

#[path = "../../server/tests/common/deploy_support.rs"]
mod deploy_support;

use deploy_support::{Site, check_config, packaging_dir};

const BIN: &str = env!("CARGO_BIN_EXE_graftwood-daemon");

#[test]
fn the_production_and_docker_examples_are_valid_daemon_configurations() {
    let site = Site::new();
    let (ok, out) = check_config(BIN, &site.config("config/daemon.toml"), &[]);
    assert!(ok, "{out}");
    let (ok, out) = check_config(
        BIN,
        &site.config("docker/daemon.toml"),
        &[
            ("GRAFTWOOD_TOKEN", "a development token"),
            ("GRAFTWOOD_UPSTREAM_TOKEN", "a development token"),
        ],
    );
    assert!(ok, "{out}");
    // The configuration the Kubernetes manifest carries is accepted too.
    let (ok, out) = check_config(
        BIN,
        &site.configmap("kubernetes/daemon.yaml", "daemon.toml"),
        &[("GRAFTWOOD_UPSTREAM_TOKEN", "a token")],
    );
    assert!(ok, "the ConfigMap's daemon.toml: {out}");
}

#[test]
fn the_packaging_daemon_config_is_valid() {
    let site = Site::new();
    let (ok, out) = check_config(
        BIN,
        &site.config_at(&packaging_dir(), "config/daemon.toml"),
        &[],
    );
    assert!(ok, "{out}");
}
