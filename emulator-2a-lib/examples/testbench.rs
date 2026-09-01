//! A worked testbench, of the shape a course would use to grade submissions.
//!
//! Run it with:
//!
//! ```text
//! cargo run --example testbench
//! ```
//!
//! Copy this file into your own crate, point `Program::file` at the program you
//! want to check, and replace the cases. The only dependency you need is
//!
//! ```toml
//! [dependencies]
//! emulator-2a-lib = { path = "../2a-emulator/emulator-2a-lib" }
//! ```
//!
//! It exits `0` when everything passes and `1` otherwise, so it drops straight
//! into CI. The same cases work unchanged inside a `#[test]` — use
//! `assert!(report.passed(), "{}", report)` instead of the exit code.

use emulator_2a_lib::testbench::prelude::*;

/// The program under test. In a real harness this would be
/// `Program::file("submissions/alice/shift16.asm")`.
///
/// It reads a 16-bit value from the input registers — `FE` low, `FF` high —
/// shifts it left by one, and writes it back to the output registers.
const SHIFT16: &str = r#"#! mrasm
    LD R0, (0xFE)
    LD R1, (0xFF)
    LSL R0
    RLC R1
    ST (0xFE), R0
    ST (0xFF), R1
    STOP
"#;

/// A polling edge counter, to show a signal that changes during the run.
///
/// Anchored to the crate directory so the example works whichever directory
/// `cargo run` is invoked from. In your own harness a plain relative path is
/// usually what you want.
const EDGE_COUNTER: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../testing/programs/27-uio1-polling-counter.asm"
);

fn main() {
    let mut failed = false;

    failed |= !table_driven_cases();
    failed |= !a_changing_signal();
    failed |= !the_harness_catches_a_wrong_program();

    std::process::exit(if failed { 1 } else { 0 });
}

/// The common shape: a table of inputs and the outputs they should produce.
fn table_driven_cases() -> bool {
    let mut bench = TestBench::new("shift16")
        .program(SHIFT16)
        .max_cycles(10_000);

    //                        input   expected
    for &(input, expected) in &[
        (0x0000u16, 0x0000u16),
        (0x0001, 0x0002),
        (0x1234, 0x2468),
        (0x00FF, 0x01FE), // the carry crosses the byte boundary
        (0x8000, 0x0000), // the top bit falls off
        (0xFFFF, 0xFFFE),
    ] {
        bench.add(
            TestCase::new(format!("{:#06X}", input))
                .input_u16(input)
                .expect_stopped()
                .expect_output_u16(expected)
                // Prefer a bound to an exact count: every bus access below
                // 0xF0 costs an extra wait cycle, so exact numbers are brittle.
                .expect_cycles_at_most(200),
        );
    }

    let report = bench.run();
    print!("{report}");
    report.passed()
}

/// Inputs that move while the program runs — the thing the CLI cannot express.
fn a_changing_signal() -> bool {
    let report = TestCase::new("counts rising edges on UIO1")
        .program(Program::file(EDGE_COUNTER))
        // 100 cycles low, 100 high, for the whole run. `square_wave_hz` takes a
        // frequency instead, converted using the case's `clock`.
        .square_wave(UioPin::Uio1, 100)
        .max_cycles(20_000)
        .expect_running()
        // The program polls, so it cannot see every edge — bound it instead of
        // demanding an exact count.
        .expect(Probe::OutputFf, Matcher::AtLeast(Value::Byte(1)))
        .expect_uio_is_output(UioPin::Uio1, false)
        .run();

    print!("{report}");
    report.passed()
}

/// The discipline that makes the rest of this trustworthy.
///
/// A harness that never reports anything is worthless, so point it at a program
/// you know to be wrong and check that it says so. This one runs the shift
/// expectations against a program that merely copies its input.
fn the_harness_catches_a_wrong_program() -> bool {
    const COPY: &str = r#"#! mrasm
        LD R0, (0xFE)
        LD R1, (0xFF)
        ST (0xFE), R0
        ST (0xFF), R1
        STOP
    "#;

    let mut bench = TestBench::new("negative control")
        .program(COPY)
        .max_cycles(10_000);
    for input in [0x0001u16, 0x1234, 0x00FF, 0xFFFF] {
        bench.add(
            TestCase::new(format!("{:#06X}", input))
                .input_u16(input)
                .expect_output_u16(input.wrapping_shl(1)),
        );
    }

    let report = bench.run();
    // Inverted on purpose: this passes when the harness *fails* the copy.
    let caught = !report.passed();
    println!(
        "negative control: the harness {} a program that does not shift",
        if caught { "caught" } else { "MISSED" }
    );
    caught
}
