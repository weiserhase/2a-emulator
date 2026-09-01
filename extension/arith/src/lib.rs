//! Shared pieces for the `harness-lsl16-n.asm` testbenches.
//!
//! Everything both the fixed-case tests and the full-range sweep need lives
//! here, so there is exactly one definition of what the program is *supposed*
//! to do. If [`expected`] and the assembly ever disagree, one of them is wrong
//! and the tests say which inputs expose it.

use emulator_2a_lib::testbench::prelude::*;

/// The program under test.
///
/// Anchored to this crate's directory so the tests and the sweep binary work
/// whichever directory they are invoked from.
pub const HARNESS_PATH: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/harness-lsl16-n.asm");

/// Where the harness leaves its stack pointer, from `LDSP 0xEF`.
pub const STACK_BASE: u8 = 0xEF;

/// The harness compiled once, cheap to clone.
///
/// Every case in a [`TestBench`] should share one of these: the program is
/// compiled on first use and never again, which is what makes a 16.7-million
/// case sweep affordable.
pub fn harness() -> Program {
    Program::file(HARNESS_PATH)
}

/// What `harness-lsl16-n.asm` should produce for `value` shifted left by `n`.
///
/// The reference model. Note the difference from Rust's `<<`, which is **not**
/// a drop-in substitute here:
///
/// - Rust's `u16 << n` panics in debug and masks `n` to 4 bits in release, so
///   `1u16 << 16` is `1`, not `0`.
/// - The routine shifts one bit at a time, `n` times, so every bit is gone once
///   `n` reaches 16 and stays gone up to `n = 255`.
///
/// Getting this wrong is the single most likely way to write a sweep that
/// reports 60 000 false failures.
pub fn expected(value: u16, n: u8) -> u16 {
    if n >= 16 {
        0
    } else {
        value << n
    }
}

/// How many clock cycles the harness takes for a shift of `n`.
///
/// Measured against this tree and exact for every `n` in `0..=255`: 141 cycles
/// of fixed setup and teardown, plus 105 per iteration of the `WHILE` loop.
/// The loop body does not branch on the data, so the cost depends on `n` alone
/// — which is worth pinning, because a data-dependent shift routine would be a
/// bug in a program meant to be constant-time in its value.
pub fn expected_cycles(n: u8) -> usize {
    141 + 105 * n as usize
}

/// A cycle budget with room to spare for any `n`.
pub const BUDGET: usize = 40_000;

/// One case: feed `value` and `n` in, expect the shifted result out.
///
/// Also asserts the things that should hold for *every* input — the machine
/// stops cleanly and the stack is balanced — so the sweep checks them 16.7
/// million times for free.
pub fn case(value: u16, n: u8) -> TestCase {
    TestCase::new(format!("{value:#06X} << {n}"))
        .program(harness())
        // Naming the registers makes the program's contract readable here
        // rather than something you have to go and look up: the value goes in
        // FE/FF low byte first, and N in FC.
        .input_u16_from(InputRegister::Fe, value)
        .input(InputRegister::Fc, n)
        .max_cycles(BUDGET)
        .expect_stopped()
        .expect_output_u16(expected(value, n))
        .expect_stack_depth(STACK_BASE, 0)
}

/// The same case, but sharing an already-compiled program.
///
/// [`case`] builds a fresh [`Program`] each time, which re-reads the file. For
/// a sweep, compile once and pass it in.
pub fn case_with(program: &Program, value: u16, n: u8) -> TestCase {
    case(value, n).program(program.clone())
}
