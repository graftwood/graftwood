//! Checks the system clock's readings and the fixed clock's constancy.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::{Clock, FixedClock, SystemClock};

#[test]
fn a_fixed_clock_repeats_its_instant() {
    let clock = FixedClock(99);
    assert_eq!(clock.now_millis(), 99);
    assert_eq!(clock.now_millis(), 99);
}

#[test]
fn fixed_clocks_compare_by_instant() {
    assert_eq!(FixedClock(1), FixedClock(1));
    assert_ne!(FixedClock(1), FixedClock(2));
}

#[test]
fn the_system_clock_is_after_2020_and_monotone_enough() {
    let first = SystemClock.now_millis();
    let second = SystemClock.now_millis();
    assert!(first > 1_600_000_000_000);
    assert!(second >= first);
}

#[test]
fn clocks_can_be_used_through_a_trait_object() {
    let clocks: Vec<Box<dyn Clock>> = vec![Box::new(SystemClock), Box::new(FixedClock(5))];
    assert_eq!(clocks[1].now_millis(), 5);
    assert!(clocks[0].now_millis() > 0);
}
