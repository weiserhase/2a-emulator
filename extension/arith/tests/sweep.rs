//! `harness-lsl16-n.asm` over its whole input range.
//!
//! ```text
//! cargo test                                  # the bounded sweep below
//! cargo test --release -- --ignored           # all 16 777 216 inputs, ~2 min
//! ```
//!
//! The exhaustive test is `#[ignore]`d because a debug build is about thirty
//! times slower, which turns two minutes into an hour. Everything else about it
//! is an ordinary test.

use arith_testbench::{case_with, harness};
use emulator_2a_lib::testbench::prelude::*;

/// Every 16-bit value at one shift amount. Returns how many disagreed.
///
/// One shift at a time is what keeps memory flat: 65 536 cases are built, run
/// and dropped before the next shift starts. All 16.7 million at once would
/// need gigabytes.
fn sweep(program: &Program, n: u8) -> usize {
    let mut bench = TestBench::new(format!("N = {n}"))
        .program(program.clone())
        // 65 536 finished machines are not worth keeping; failures still carry
        // every assertion that went wrong.
        .retention(Retention::None);
    bench.extend((0..=u16::MAX).map(|value| case_with(program, value, n)));

    let report = bench.run_parallel();
    if !report.passed() {
        println!("{report}");
    }
    report.counts().failed
}

/// Every value, at the two shift amounts that say the most.
///
/// `N = 1` has to move every bit exactly one place, carry included; `N = 16`
/// has to clear the value entirely. Together they cover the whole 16-bit value
/// range in a few seconds, so the sweep machinery is exercised on every
/// `cargo test` rather than only when someone remembers `--ignored`.
#[test]
fn every_value_at_the_shifts_that_say_the_most() {
    let program = harness();
    let failed: usize = [1u8, 16].iter().map(|&n| sweep(&program, n)).sum();
    assert_eq!(failed, 0, "{failed} inputs disagreed with the model");
}

/// Every value at every shift amount: 65 536 x 256 = 16 777 216 runs.
///
/// Genuinely exhaustive — there is no input this program can be given that is
/// not checked here.
#[test]
#[ignore = "exhaustive and slow; run with: cargo test --release -- --ignored"]
fn every_input() {
    let program = harness();
    let failed: usize = (0..=u8::MAX).map(|n| sweep(&program, n)).sum();
    assert_eq!(
        failed, 0,
        "{failed} of 16777216 inputs disagreed with the model"
    );
}
