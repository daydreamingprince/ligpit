//! Tests for the shared CPU-time measuring helper with a pretend coarse clock.

mod common;

use common::{detect_clock_step_with_clock, measure_with_clock};
use std::cell::Cell;
use std::time::Duration;

const STEP_NS: u64 = 15_625_000;

fn coarse(nanoseconds: u64) -> Duration {
    Duration::from_nanos((nanoseconds / STEP_NS) * STEP_NS)
}

#[test]
fn coarse_clock_measurement_repeats_short_work_and_divides() {
    let step = Duration::from_nanos(STEP_NS);

    let probe = Cell::new(0u64);
    let detected = detect_clock_step_with_clock(|| {
        probe.set(probe.get() + 4_000_000);
        coarse(probe.get())
    });
    assert_eq!(detected, step);

    let work = Cell::new(0u64);
    let mut now = || coarse(work.get());
    let mut measure = || {
        work.set(work.get() + 4_000_000);
    };
    let ((), average, runs) = measure_with_clock("4 ms work", step, &mut now, &mut measure);
    assert_eq!(runs, 40);
    assert_eq!(average, Duration::from_nanos(3_906_250));

    let work = Cell::new(0u64);
    let mut now = || coarse(work.get());
    let mut measure = || {
        work.set(work.get() + 200_000_000);
    };
    let ((), average, runs) = measure_with_clock("200 ms work", step, &mut now, &mut measure);
    assert_eq!(runs, 1);
    assert_eq!(average, Duration::from_nanos(187_500_000));
}
