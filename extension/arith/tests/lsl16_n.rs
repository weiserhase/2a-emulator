//! Fixed and special cases for `harness-lsl16-n.asm`.
//!
//! The routine shifts a 16-bit value (`FE` low, `FF` high) left by `N` (`FC`).
//! This file covers the cases worth naming — the boundaries, the degenerate
//! inputs and a handful of ordinary ones — and runs in a second.
//!
//! The exhaustive counterpart is the `sweep` binary:
//!
//! ```text
//! cargo test                       # this file
//! cargo run --release --bin sweep  # every input, all 16.7 million of them
//! ```
//!
//! Every property here is stated once, as a table of cases, and checked against
//! [`arith_testbench::expected`]. The last test in the file is a negative
//! control: it feeds the harness an expectation that must fail, because a
//! testbench that cannot fail is not measuring anything.

use arith_testbench::{case, expected, expected_cycles, harness, BUDGET, STACK_BASE};
use emulator_2a_lib::testbench::prelude::*;

/// Run a table of `(value, n)` pairs against the reference model.
fn check(name: &str, cases: impl IntoIterator<Item = (u16, u8)>) {
    let program = harness();
    let mut bench = TestBench::new(name).program(program);
    for (value, n) in cases {
        bench.add(case(value, n));
    }
    let report = bench.run();
    assert!(report.passed(), "{report}");
}

// ---------------------------------------------------------------------------
// Special cases
// ---------------------------------------------------------------------------

#[test]
fn n_zero_pipes_the_input_straight_through() {
    // The routine copies input to output *before* the loop precisely so that
    // N = 0 works. If that copy were dropped, the output would be whatever was
    // left in INT16OUT from last time — which is zero on a fresh machine, so
    // only a non-zero input catches it.
    check(
        "N = 0",
        [0x0000, 0x0001, 0x00FF, 0x0100, 0x1234, 0x8000, 0xFFFF].map(|value| (value, 0u8)),
    );
}

#[test]
fn shifting_by_one_doubles_the_value() {
    check(
        "N = 1",
        [0x0000, 0x0001, 0x0002, 0x1234, 0x4000, 0x7FFF].map(|value| (value, 1u8)),
    );
}

#[test]
fn the_carry_crosses_the_byte_boundary() {
    // The low byte's bit 7 has to reach the high byte's bit 0. This is the
    // whole reason `LSL16` uses `LSL` then `ADC` rather than two `LSL`s, so it
    // is the first thing to break if that pairing is disturbed.
    check(
        "carry across the byte boundary",
        [
            (0x0080, 1), // the single bit steps from bit 7 to bit 8
            (0x00FF, 1),
            (0x00FF, 8),
            (0x0055, 1),
            (0x00AA, 1),
            (0x1234, 8),
        ],
    );
}

#[test]
fn bits_shifted_off_the_top_are_lost() {
    check(
        "bits fall off the top",
        [
            (0x8000, 1), // the only set bit falls off
            (0xC000, 1),
            (0xFFFF, 1),
            (0x8001, 1),
            (0xFFFF, 8),
            (0xFF00, 8),
        ],
    );
}

#[test]
fn shifting_by_a_whole_byte_moves_the_low_byte_up() {
    check(
        "N = 8",
        [0x0001, 0x0012, 0x00FF, 0x1234, 0xABCD].map(|v| (v, 8u8)),
    );
}

#[test]
fn the_last_surviving_bit_is_at_n_15() {
    // Bit 0 shifted by 15 lands on bit 15; shifted by 16 it is gone. These two
    // cases sit either side of the only interesting boundary in the routine.
    check(
        "N = 15 and 16",
        [(0x0001, 15), (0x0001, 16), (0x0003, 15), (0xFFFF, 15)],
    );
}

#[test]
fn n_of_sixteen_or_more_clears_everything() {
    // The routine shifts one bit at a time, so once N reaches 16 nothing is
    // left, and it stays that way all the way to N = 255. There is **no**
    // wraparound: this is where a model written as Rust's `<<` would disagree,
    // because `1u16 << 16` masks the shift and yields 1.
    let mut cases = Vec::new();
    for n in [16u8, 17, 31, 32, 64, 100, 128, 200, 254, 255] {
        for value in [0x0001u16, 0x1234, 0x8000, 0xFFFF] {
            cases.push((value, n));
        }
    }
    check("N >= 16", cases);

    // Stated directly, so the property is visible and not just implied by the
    // table above.
    for n in [16u8, 17, 100, 255] {
        assert_eq!(expected(0xFFFF, n), 0, "N = {n} should clear every bit");
    }
}

#[test]
fn zero_stays_zero_for_every_n() {
    check("value = 0", (0u8..=255).step_by(17).map(|n| (0x0000, n)));
}

#[test]
fn all_ones_degrades_one_bit_at_a_time() {
    // 0xFFFF shifted by N leaves exactly 16 - N ones at the top, which makes
    // an off-by-one in the loop count immediately visible.
    check("value = 0xFFFF", (0u8..=16).map(|n| (0xFFFF, n)));
}

#[test]
fn a_walking_single_bit_lands_where_it_should() {
    // Every single-bit input, shifted by every amount that keeps it in range
    // and by one more that does not.
    let mut cases = Vec::new();
    for bit in 0..16u32 {
        let value = 1u16 << bit;
        for n in [0u8, 1, 7, 8, 15, 16] {
            cases.push((value, n));
        }
        // The exact shift that pushes this bit off the top.
        cases.push((value, (16 - bit) as u8));
    }
    check("walking single bit", cases);
}

// ---------------------------------------------------------------------------
// Ordinary cases
// ---------------------------------------------------------------------------

#[test]
fn ordinary_values_and_shifts() {
    check(
        "ordinary cases",
        [
            (0x1234, 1),
            (0x1234, 4),
            (0x0F0F, 4),
            (0x2468, 3),
            (0xABCD, 2),
            (0x0123, 5),
            (0x4321, 6),
            (0x7FFF, 1),
            (0x0100, 7),
            (0xBEEF, 3),
            (0xDEAD, 9),
            (0xCAFE, 12),
        ],
    );
}

// ---------------------------------------------------------------------------
// Properties that should hold for every input
// ---------------------------------------------------------------------------

#[test]
fn the_routine_always_stops_cleanly_and_balances_the_stack() {
    // `case` asserts both of these for every case in this file, but stating it
    // once on its own makes the intent explicit: the harness must reach its
    // `STOP` — never an error halt from a stack overflow or a runaway PC — and
    // must leave the stack exactly where `LDSP` put it, however deep the
    // nested `CALL`s went.
    let program = harness();
    let mut bench = TestBench::new("stops cleanly, stack balanced").program(program);
    for n in [0u8, 1, 15, 16, 255] {
        bench.add(
            case(0xFFFF, n)
                .expect_stopped()
                .expect_stack_pointer(STACK_BASE)
                .expect_stack_depth(STACK_BASE, 0),
        );
    }
    let report = bench.run();
    assert!(report.passed(), "{report}");
}

#[test]
fn the_cost_is_linear_in_n_and_independent_of_the_value() {
    // 141 cycles of setup plus 105 per shift. The loop body does not branch on
    // the data, so two different values must cost exactly the same — a routine
    // whose timing leaked its input would show up right here.
    let program = harness();
    let mut bench = TestBench::new("cycle cost").program(program);
    for n in [0u8, 1, 2, 8, 15, 16, 17, 100, 255] {
        for value in [0x0000u16, 0xFFFF, 0x1234] {
            bench.add(case(value, n).expect_cycles(expected_cycles(n)));
        }
    }
    let report = bench.run();
    assert!(report.passed(), "{report}");
}

#[test]
fn the_input_registers_are_left_alone() {
    // 0xFC..0xFF read as the *input* registers; the outputs at 0xFE/0xFF are a
    // separate, write-only pair. So the harness writing its result must not
    // disturb what was fed in.
    let report = case(0x1234, 3)
        .expect_bus(0xFE, 0x34)
        .expect_bus(0xFF, 0x12)
        .expect_bus(0xFC, 3)
        .run();
    assert!(report.passed(), "{report}");
}

#[test]
fn a_short_cycle_budget_shows_up_as_a_run_that_did_not_finish() {
    // Worth knowing what a too-small budget looks like, so it is never mistaken
    // for a wrong answer: the machine is still `Running`, not `Stopped`.
    let report = TestCase::new("starved of cycles")
        .program(harness())
        .input_u16(0xFFFF)
        .input_fc(255)
        .max_cycles(1_000) // needs 26 916
        .expect_stopped()
        .run();
    assert!(
        !report.passed(),
        "1000 cycles cannot finish a 255-step shift"
    );
    assert_eq!(report.stop_reason, Some(StopReason::CycleLimit));
}

// ---------------------------------------------------------------------------
// The negative control
// ---------------------------------------------------------------------------

#[test]
fn the_testbench_catches_a_wrong_answer() {
    // A testbench that never fails is worthless, so check that this one can.
    // Every expectation is deliberately off by one shift.
    let program = harness();
    let mut bench = TestBench::new("negative control").program(program);
    for (value, n) in [(0x1234u16, 1u8), (0x00FF, 1), (0x0001, 15), (0xFFFF, 4)] {
        bench.add(
            TestCase::new(format!("{value:#06X} << {n}"))
                .input_u16(value)
                .input_fc(n)
                .max_cycles(BUDGET)
                // The answer for n + 1, which is never the answer for n here.
                .expect_output_u16(expected(value, n + 1)),
        );
    }
    let report = bench.run();
    assert!(
        !report.passed(),
        "the testbench failed to notice four wrong answers"
    );
    assert_eq!(report.counts().failed, 4);

    // And a wrong model of N >= 16 — the mistake a Rust `<<` would make — is
    // caught too.
    let masked_like_rust = 0x0001u16 << (16u8 % 16); // = 1, the wrong answer
    let report = TestCase::new("N = 16 must clear, not wrap")
        .program(harness())
        .input_u16(0x0001)
        .input_fc(16)
        .max_cycles(BUDGET)
        .expect_output_u16(masked_like_rust)
        .run();
    assert!(
        !report.passed(),
        "N = 16 must clear the value, not wrap the shift like Rust's `<<`"
    );
}
