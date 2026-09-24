//! Verify that a program does what it is supposed to do.
//!
//! A testbench compiles a program, runs it under a chosen set of inputs, and
//! checks what came out. It is meant to be used from *outside* this crate — a
//! grading harness for a course, a `#[test]` file next to an assembly program —
//! so everything here is plain Rust with no spec file and no macro.
//!
//! ```
//! use emulator_2a_lib::testbench::TestCase;
//!
//! const DOUBLE: &str = r#"#! mrasm
//!     LD R0, (0xFE)
//!     LSL R0
//!     ST (0xFF), R0
//!     STOP
//! "#;
//!
//! let report = TestCase::new("doubles 21")
//!     .program(DOUBLE)
//!     .input_fe(21)
//!     .max_cycles(1_000)
//!     .expect_stopped()
//!     .expect_output_ff(42)
//!     .run();
//!
//! assert!(report.passed(), "{}", report);
//! ```
//!
//! # What it adds over [`run … verify`](crate::runner)
//!
//! The [`runner`](crate::runner) sets the inputs once and checks three things:
//! the machine state and the two output registers. A testbench can change an
//! input *during* a run, and can check memory, registers, flags, cycle counts
//! and the whole MR2DA2 board — and it reports **every** failed expectation
//! rather than the first.
//!
//! # Stating expectations
//!
//! Every method on [`TestCase`] is one of three shapes, and the name says
//! which:
//!
//! | Shape | Means | Example |
//! |---|---|---|
//! | bare name | an initial value, set before the first cycle | `.input_fc(3)` |
//! | `_at` suffix | a stimulus, applied before a chosen cycle | `.input_fc_at(5_000, 7)` |
//! | `expect_` prefix | an expectation, checked after the run | `.expect_output_ff(42)` |
//!
//! Underneath, an expectation is a [`Probe`] — what to read — paired with a
//! [`Matcher`] — how to compare it. Reach for [`TestCase::expect`] directly
//! when no `expect_*` shorthand fits.
//!
//! # Many cases at once
//!
//! [`TestBench`] groups cases that share a program. The program is compiled
//! once however many cases use it, and a case that fails to compile fails on
//! its own rather than taking the run down with it.
//!
//! ```
//! use emulator_2a_lib::testbench::{TestBench, TestCase};
//!
//! # const DOUBLE: &str = "#! mrasm\n LD R0, (0xFE)\n LSL R0\n ST (0xFF), R0\n STOP\n";
//! let mut bench = TestBench::new("double").program(DOUBLE).max_cycles(1_000);
//! bench.extend((0u8..64).map(|input| {
//!     TestCase::new(format!("double {input}"))
//!         .input_fe(input)
//!         .expect_stopped()
//!         .expect_output_ff(input * 2)
//! }));
//!
//! let report = bench.run();
//! assert!(report.passed(), "{}", report);
//! ```
//!
//! # Signals that change during a run
//!
//! Anything that has to move while the program is running is a
//! [`Stimulus`] on a [`Schedule`], or a square wave held on a
//! universal I/O pin for the whole run:
//!
//! ```
//! # use emulator_2a_lib::{machine::UioPin, testbench::TestCase};
//! # let case =
//! TestCase::new("responds to a changing input")
//!     .program("#! mrasm\n LOOP: JR LOOP\n")
//!     .input_fd(42)
//!     .input_fd_at(5_000, 7)                    // change an input mid-run
//!     .square_wave(UioPin::Uio1, 250)           // 250 cycles low, 250 high
//!     .key_interrupt_at(1_000)
//!     .cpu_reset_at(8_000)
//!     .max_cycles(10_000)
//!     .expect_running();
//! ```
//!
//! # From `cargo test` and from CI
//!
//! In a `#[test]`, assert on the report and print it — the `Display` impl lists
//! every failure with what was expected and what was found:
//!
//! ```no_run
//! # use emulator_2a_lib::testbench::TestBench;
//! # let report = TestBench::new("x").program("#! mrasm\n STOP\n").run();
//! assert!(report.passed(), "{}", report);
//! ```
//!
//! In a `main`, use the exit code:
//!
//! ```no_run
//! # use emulator_2a_lib::testbench::TestBench;
//! # let report = TestBench::new("x").program("#! mrasm\n STOP\n").run();
//! println!("{report}");
//! std::process::exit(report.exit_code());
//! ```
//!
//! # Validate the testbench itself
//!
//! A testbench that never reports anything is worthless. Run yours once against
//! a program you know to be wrong, and check that it fails. Every `expect_*`
//! helper in this module has a test that does exactly that.
//!
//! # Things that will surprise you
//!
//! - **Exact cycle counts are brittle.** Every bus access below `0xF0` costs an
//!   extra wait cycle, so a small edit moves the number. Prefer
//!   [`TestCase::expect_cycles_at_most`].
//! - **A universal I/O pin the program configured as an output ignores what you
//!   drive onto it.** The report says so in a note when it happens.
//! - **[`StepMode::Assembly`](crate::machine::StepMode::Assembly) redefines
//!   "cycle"** for the budget, for schedules and for
//!   [`TestCase::expect_cycles`].
//! - **The INTERRUPT key only reaches a program that enabled it** by setting
//!   MICR bit 0. So does the interrupt timer.

mod bench;
mod case;
mod engine;
mod probe;
mod program;
mod report;
mod stimulus;
mod stop;
#[cfg(test)]
mod tests;

pub use bench::{Retention, TestBench};
pub use case::TestCase;
pub use engine::RunOutcome;
pub use probe::{Assertion, Matcher, Probe, TypeMismatch, Value};
pub use program::{Program, ProgramError};
pub use report::{AssertionReport, CaseReport, Counts, Report};
pub use stimulus::{Drive, Schedule, ScheduledStimulus, Stimulus};
pub use stop::{StopCondition, StopReason, DEFAULT_MAX_CYCLES};

/// Everything needed to write a testbench, in one import.
///
/// ```
/// use emulator_2a_lib::testbench::prelude::*;
///
/// let report = TestCase::new("halts")
///     .program("#! mrasm\n    STOP\n")
///     .expect_state(State::Stopped)
///     .run();
/// assert!(report.passed());
/// ```
pub mod prelude {
    pub use super::{
        CaseReport, Counts, Matcher, Probe, Program, Report, Retention, RunOutcome, Schedule,
        Stimulus, StopReason, TestBench, TestCase, Value,
    };
    pub use crate::compiler::AssemblerWarning;
    pub use crate::machine::{
        Flags, InputRegister, MachineConfig, RegisterNumber, SquareWave, State, StepMode,
        SupervisionWarning, UioPin, DAICR, DAISR, DASR, DEFAULT_CLOCK_FREQUENCY, MISR,
    };
}
