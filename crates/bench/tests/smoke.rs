//! The benchmark harness works: small, quick, and checking that what it
//! reports is sane, not how fast the machine is.

use std::time::Duration;

use graftwood_bench::{Fleet, checkout, hit_rate, merge_rate, targets};

#[test]
fn every_scenario_runs_and_reports_sensible_numbers() {
    let fleet = Fleet::start_with(3);
    let tip = fleet.populate(120, 12, 600);

    let c = checkout(&fleet, &tip, 2, 2, Duration::from_millis(600));
    assert_eq!(c.files, 120, "the checkout holds every file");
    assert_eq!(c.warm.len(), 2);
    assert!(c.completed >= 2, "{c:?}");
    let json = c.json();
    assert!(json["per_second"].as_f64().unwrap() > 0.0);
    assert!(json["daemons_needed_for_target"].as_f64().unwrap() >= 1.0);

    let h = hit_rate(&fleet, 30, 5);
    assert_eq!(h.nodes, 3);
    assert!(
        h.daemon_rate() > 0.95,
        "a warm daemon serves from itself: {h:?}"
    );
    // The cache cannot do better than the other nodes asking for the same
    // new objects allow, and does about that well.
    assert!(h.cache_rate() <= h.cache_ceiling() + 1e-9, "{h:?}");
    assert!(h.cache_rate() > h.cache_ceiling() - 0.2, "{h:?}");

    let m = merge_rate(&fleet, 3, Duration::from_millis(800));
    assert!(m.landed > 0, "{m:?}");
    assert_eq!(m.failed, 0, "{m:?}");
    assert!(m.latency.percentile_ms(50.0) > 0.0);
    assert!(m.latency.percentile_ms(99.0) >= m.latency.percentile_ms(50.0));
    // What landed is on main, on top of where it began.
    let mut client =
        graftwood_client::Client::connect_tcp(fleet.server, &graftwood_client::Options::default())
            .unwrap();
    let head = client
        .get_ref(&graftwood_bench::repo(), &"main".parse().unwrap())
        .unwrap()
        .unwrap();
    assert_ne!(head, tip);
    assert!(
        client
            .is_ancestor(&graftwood_bench::repo(), &tip, &head)
            .unwrap()
    );
    assert!(m.json()["headroom"].as_f64().unwrap() > 0.0);
}

#[test]
fn the_targets_are_the_design_targets() {
    assert!((targets::merges_per_second() - 0.347).abs() < 0.001);
    assert!((targets::checkouts_per_second() - 289.3).abs() < 0.1);
    assert_eq!(targets::HIT_RATE, 0.99);
}
