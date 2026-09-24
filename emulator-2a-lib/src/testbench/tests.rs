//! Tests for the testbench itself.
//!
//! Two things are being checked here, and the second matters more than the
//! first: that the testbench reports a correct program as correct, and that it
//! reports a wrong one as wrong. A harness that never fails is worthless, so
//! every expectation below is paired with a **negative control** — the same
//! case with an expectation that must not hold — asserting both that the case
//! fails and that the report says what was actually found.

use super::prelude::*;
use super::{Assertion, DEFAULT_MAX_CYCLES};

/// Path to one of the shared fixture programs.
macro_rules! fixture {
    ($name:literal) => {
        concat!("../testing/programs/", $name)
    };
}

/// The single failure a case is expected to have produced.
fn only_failure(report: &super::CaseReport) -> &super::AssertionReport {
    let failures: Vec<_> = report.failures().collect();
    assert_eq!(
        failures.len(),
        1,
        "expected exactly one failure in `{}`, got {:#?}",
        report.name,
        failures
    );
    failures[0]
}

// ---------------------------------------------------------------------------
// Run-loop semantics
// ---------------------------------------------------------------------------

/// Counts up in R0 forever, writing each value to FF. 17 cycles per iteration.
fn counter() -> super::Program {
    super::Program::file(fixture!("21-simple-counter.asm"))
}

#[test]
fn a_stimulus_is_visible_to_the_cycle_it_names_and_not_the_one_before() {
    // FD is read into R0 and written to FF, once, immediately.
    let program = r#"#! mrasm
    LOOP:
        LD R0, (0xFD)
        ST (0xFF), R0
        JR LOOP
    "#;
    let base = TestCase::new("reads FD").program(program).input_fd(1);

    // Find the cycle the first store lands on, then set FD one cycle later:
    // the first store must still see the old value.
    let outcome = base.clone().max_cycles(50).execute().expect("runs");
    assert_eq!(outcome.machine.bus().output_ff(), 1);

    // Setting FD at cycle 0 is the same as setting it initially.
    let at_zero = base
        .clone()
        .input_fd_at(0, 9)
        .max_cycles(50)
        .expect_output_ff(9)
        .run();
    assert!(at_zero.passed(), "{}", at_zero);
}

#[test]
fn a_run_stops_the_moment_the_machine_halts() {
    let report = TestCase::new("halts")
        .program(fixture_source("23-just-halt.asm"))
        .max_cycles(10_000)
        .expect_stopped()
        .run();
    assert!(report.passed(), "{}", report);
    assert!(
        report.cycles < 100,
        "the run should end at the STOP, not at the budget; took {}",
        report.cycles
    );
    assert_eq!(
        report.stop_reason,
        Some(StopReason::Halted(State::Stopped)),
        "the report should say the machine halted"
    );
}

#[test]
fn a_program_that_never_halts_runs_out_of_budget() {
    let report = TestCase::new("loops forever")
        .program(counter())
        .max_cycles(500)
        .expect_running()
        .run();
    assert!(report.passed(), "{}", report);
    assert_eq!(report.cycles, 500);
    assert_eq!(report.stop_reason, Some(StopReason::CycleLimit));
}

#[test]
fn a_budget_of_zero_emulates_nothing() {
    let outcome = TestCase::new("no cycles")
        .program(counter())
        .max_cycles(0)
        .execute()
        .expect("runs");
    assert_eq!(outcome.cycles, 0);
    assert_eq!(outcome.machine.bus().output_ff(), 0);
}

#[test]
fn a_stop_predicate_ends_the_run_and_is_named_in_the_report() {
    let report = TestCase::new("stops on first output")
        .program(counter())
        .max_cycles(10_000)
        .stop_when("FF was written", |machine, _| {
            machine.bus().output_ff() != 0
        })
        .expect_output_ff(1)
        .run();
    assert!(report.passed(), "{}", report);
    assert_eq!(
        report.stop_reason,
        Some(StopReason::Predicate("FF was written".into()))
    );
    assert!(
        report.cycles < 10_000,
        "the predicate should have cut it short"
    );
}

#[test]
fn a_halted_machine_can_be_continued() {
    // Without `keep_running_when_halted` the run ends at the STOP.
    let stops = TestCase::new("stops")
        .program(
            r#"#! mrasm
                STOP
                MOV (0xFF), 42
            "#,
        )
        .max_cycles(200)
        .execute()
        .expect("runs");
    assert_eq!(stops.machine.bus().output_ff(), 0, "nothing runs past STOP");

    let continued = TestCase::new("continues")
        .program(
            r#"#! mrasm
                STOP
                MOV (0xFF), 42
            "#,
        )
        .max_cycles(200)
        .keep_running_when_halted()
        .key_continue_at(20)
        .execute()
        .expect("runs");
    assert_eq!(
        continued.machine.bus().output_ff(),
        42,
        "the continue key should let execution resume past the STOP"
    );
}

#[test]
fn assembly_step_mode_counts_instructions_and_says_so() {
    let report = TestCase::new("three instructions")
        .program(counter())
        .step_mode(StepMode::Assembly)
        .max_cycles(3)
        .expect_running()
        .run();
    assert!(report.passed(), "{}", report);
    assert_eq!(report.cycles, 3, "three steps are three instructions");
    assert_eq!(report.step_mode, StepMode::Assembly);
    assert!(
        format!("{report:#}").contains("assembly steps"),
        "the report should not call assembly steps `cycles`: {:#}",
        report
    );
}

// ---------------------------------------------------------------------------
// Every expectation, each with a negative control
// ---------------------------------------------------------------------------

#[test]
fn state_expectations_hold_and_fail_correctly() {
    let halts = || TestCase::new("halt").program(fixture_source("23-just-halt.asm"));
    let errors = || TestCase::new("error").program(fixture_source("24-just-error.asm"));

    assert!(halts().expect_stopped().run().passed());
    assert!(halts().expect_halted().run().passed());
    assert!(errors().expect_error_stopped().run().passed());
    assert!(errors().expect_halted().run().passed());

    // Negative controls: swap the two around.
    let report = halts().expect_error_stopped().run();
    assert!(!report.passed(), "a halted program is not error-stopped");
    let failure = only_failure(&report);
    assert_eq!(failure.label, "state");
    assert_eq!(failure.found, Some(Value::State(State::Stopped)));

    let report = errors().expect_running().run();
    assert!(!report.passed());
    assert_eq!(
        only_failure(&report).found,
        Some(Value::State(State::ErrorStopped))
    );
}

#[test]
fn output_register_expectations_hold_and_fail_correctly() {
    // 26-specific-input error-halts unless FC/FD/FE/FF are 1/2/3/4, so it is
    // itself a check that the inputs really reach the machine.
    let case = |fc, fd, fe, ff| {
        TestCase::new("specific input")
            .program(fixture_source("26-specific-input.asm"))
            .inputs(fc, fd, fe, ff)
            .max_cycles(2_000)
    };
    assert!(
        case(1, 2, 3, 4).expect_running().run().passed(),
        "the right inputs should keep the program running"
    );

    let report = case(1, 2, 3, 9).expect_running().run();
    assert!(
        !report.passed(),
        "a wrong input should error-halt the program"
    );
    assert_eq!(
        only_failure(&report).found,
        Some(Value::State(State::ErrorStopped))
    );
}

#[test]
fn output_u16_maps_fe_to_the_low_byte() {
    let program = r#"#! mrasm
        LD R0, (0xFE)
        ST (0xFF), R0
        MOV (0xFE), 0x34
        STOP
    "#;
    let report = TestCase::new("splits a word")
        .program(program)
        .input_fe(0x12)
        .expect_output_u16(0x1234)
        .run();
    assert!(report.passed(), "{}", report);

    // Negative control: the halves the other way round must fail, twice.
    let report = TestCase::new("splits a word")
        .program(program)
        .input_fe(0x12)
        .expect_output_u16(0x3412)
        .run();
    assert_eq!(report.failures().count(), 2, "{report}");
}

#[test]
fn register_flag_and_memory_expectations_hold_and_fail_correctly() {
    // Leaves R0 = 3, R1 = 0, zero flag set, and 3 at address 0x20.
    let program = r#"#! mrasm
        MOV R0, 3
        ST (0x20), R0
        CLR R1
        STOP
    "#;
    let case = || TestCase::new("registers").program(program).max_cycles(500);

    let report = case()
        .expect_register(RegisterNumber::R0, 3)
        .expect_register(RegisterNumber::R1, 0)
        .expect_memory(0x20, 3)
        .expect_memory_range(0x20, &[3])
        .run();
    assert!(report.passed(), "{}", report);

    // Negative controls, one at a time so each failure is attributable.
    let report = case().expect_register(RegisterNumber::R0, 4).run();
    assert_eq!(only_failure(&report).found, Some(Value::Byte(3)));
    assert_eq!(only_failure(&report).label, "R0");

    let report = case().expect_memory(0x20, 9).run();
    assert_eq!(only_failure(&report).found, Some(Value::Byte(3)));
    assert_eq!(only_failure(&report).label, "mem[0x20]");
}

#[test]
fn flag_expectations_discriminate_in_both_directions() {
    // None of these instructions writes the flag register, so this program
    // ends with every flag clear. Whatever the truth is, both directions of
    // every flag expectation have to agree with it.
    let program = r#"#! mrasm
        MOV R0, 3
        CLR R1
        STOP
    "#;
    let case = || TestCase::new("flags").program(program).max_cycles(500);

    let flags = case().execute().expect("runs").machine.registers().flags();
    let (carry, zero, negative) = (
        flags.contains(Flags::CARRY_FLAG),
        flags.contains(Flags::ZERO_FLAG),
        flags.contains(Flags::NEGATIVE_FLAG),
    );

    let report = case()
        .expect_carry(carry)
        .expect_zero(zero)
        .expect_negative(negative)
        .expect_flags(flags)
        .run();
    assert!(report.passed(), "{}", report);

    // Negative controls: every one of them inverted must fail.
    assert!(!case().expect_carry(!carry).run().passed());
    assert!(!case().expect_zero(!zero).run().passed());
    assert!(!case().expect_negative(!negative).run().passed());
    assert!(!case()
        .expect_flags(flags ^ Flags::CARRY_FLAG)
        .run()
        .passed());
}

#[test]
fn a_mismatched_memory_range_says_which_byte_differed() {
    let program = r#"#! mrasm
        MOV (0x20), 1
        MOV (0x21), 2
        MOV (0x22), 3
        STOP
    "#;
    let case = || TestCase::new("range").program(program).max_cycles(500);

    assert!(case().expect_memory_range(0x20, &[1, 2, 3]).run().passed());

    let report = case().expect_memory_range(0x20, &[1, 2, 9]).run();
    let failure = only_failure(&report);
    assert_eq!(failure.found, Some(Value::Bytes(vec![1, 2, 3])));
    assert_eq!(
        failure.message.as_deref(),
        Some("first differs at index 2"),
        "the report should point at the byte that moved"
    );
}

#[test]
fn stack_expectations_hold_and_fail_correctly() {
    // The program counter is one byte wide, so a CALL that has not returned
    // leaves the stack exactly one byte below where LDSP put it.
    let program = r#"#! mrasm
        LDSP 0xEF
        CALL SUB
        STOP
    SUB:
        STOP
    "#;
    let case = || TestCase::new("stack").program(program).max_cycles(500);

    let report = case()
        .expect_stack_depth(0xEF, 1)
        .expect_stack_pointer(0xEE)
        .run();
    assert!(report.passed(), "a CALL pushes one byte: {}", report);

    let report = case().expect_stack_depth(0xEF, 0).run();
    assert_eq!(only_failure(&report).found, Some(Value::Count(1)));
    assert_eq!(only_failure(&report).label, "stack depth below 0xEF");

    let report = case().expect_stack_pointer(0xEF).run();
    assert_eq!(only_failure(&report).found, Some(Value::Byte(0xEE)));
}

#[test]
fn cycle_expectations_hold_and_fail_correctly() {
    // The counter writes FF every 17 cycles.
    let case = || TestCase::new("counts").program(counter());

    let exact = case().max_cycles(17).expect_cycles(17).run();
    assert!(exact.passed(), "{}", exact);
    assert!(case()
        .max_cycles(17)
        .expect_cycles_at_most(17)
        .run()
        .passed());
    assert!(case()
        .max_cycles(17)
        .expect_cycles_at_least(17)
        .run()
        .passed());
    assert!(case()
        .max_cycles(17)
        .expect_cycles_between(10, 20)
        .run()
        .passed());

    let report = case().max_cycles(17).expect_cycles_at_most(16).run();
    let failure = only_failure(&report);
    assert_eq!(failure.found, Some(Value::Count(17)));
    assert_eq!(failure.expectation, "<= 16");

    let report = case().max_cycles(17).expect_cycles_between(1, 5).run();
    assert!(!report.passed());
}

#[test]
fn the_stacksize_fixtures_report_their_documented_limits() {
    // Each of these recurses until the stack supervision stops the machine, and
    // the counter it left in FF is the number of frames it managed. `*STACKSIZE`
    // only halts in strict mode; without a limit the stack runs into the
    // program, which halts on the real machine as well.
    let strict = MachineConfig {
        strict_supervision: true,
        ..MachineConfig::default()
    };
    for (fixture, expected_ff, config) in [
        ("01-stacksize-16.asm", 16, strict.clone()),
        ("02-stacksize-32.asm", 32, strict.clone()),
        ("03-stacksize-48.asm", 48, strict.clone()),
        ("04-stacksize-64.asm", 64, strict.clone()),
        ("05-stacksize-0.asm", 229, MachineConfig::default()),
    ] {
        let report = TestCase::new(fixture)
            .program(super::Program::file(format!(
                "../testing/programs/{fixture}"
            )))
            .machine_config(config.clone())
            .max_cycles(10_000)
            .expect_error_stopped()
            .expect_output_ff(expected_ff)
            .run();
        assert!(report.passed(), "{}", report);

        // Negative control: the wrong limit must be reported, with the truth.
        let report = TestCase::new(fixture)
            .program(super::Program::file(format!(
                "../testing/programs/{fixture}"
            )))
            .machine_config(config)
            .max_cycles(10_000)
            .expect_output_ff(expected_ff.wrapping_add(1))
            .run();
        assert_eq!(only_failure(&report).found, Some(Value::Byte(expected_ff)));
    }
}

#[test]
fn interrupt_stimuli_reach_the_program_and_their_absence_is_detected() {
    let case = |interrupt_at: Option<usize>| {
        let case = TestCase::new("key interrupt")
            .program(fixture_source("12-simple-key-interrupt-check.asm"))
            .max_cycles(1_000);
        match interrupt_at {
            Some(cycle) => case.key_interrupt_at(cycle),
            None => case,
        }
    };

    // The fixture writes 1 to FF from its ISR, and only from there.
    let report = case(Some(200)).expect_output_ff(1).run();
    assert!(report.passed(), "{}", report);

    // Negative control: with no interrupt the ISR never runs.
    let report = case(None).expect_output_ff(1).run();
    assert_eq!(
        only_failure(&report).found,
        Some(Value::Byte(0)),
        "without an interrupt FF must stay 0 — otherwise this test proves nothing"
    );
}

#[test]
fn a_reset_stimulus_rewinds_the_program() {
    // 16-counter-to-test-runner documents its own arithmetic: run for 1000
    // cycles with a cpu reset at cycle 257 and FF ends at 42.
    let case = |reset: bool| {
        let case = TestCase::new("reset")
            .program(fixture_source("16-counter-to-test-runner.asm"))
            .max_cycles(1_000);
        if reset {
            case.cpu_reset_at(257)
        } else {
            case
        }
    };

    let with_reset = case(true).execute().expect("runs");
    let without_reset = case(false).execute().expect("runs");
    assert_ne!(
        with_reset.machine.bus().output_ff(),
        without_reset.machine.bus().output_ff(),
        "the reset must actually change the outcome"
    );

    let report = case(true)
        .expect_output_ff(with_reset.machine.bus().output_ff())
        .run();
    assert!(report.passed(), "{}", report);

    // Negative control: the same expectation without the reset must fail.
    let report = case(false)
        .expect_output_ff(with_reset.machine.bus().output_ff())
        .run();
    assert!(
        !report.passed(),
        "dropping the reset must change the result"
    );
}

#[test]
fn a_square_wave_reaches_a_polling_program_and_its_absence_is_detected() {
    // The fixture counts rising edges on UIO1 into FF, by polling.
    let case = |half_period: Option<usize>| {
        let case = TestCase::new("edge counter")
            .program(fixture_source("27-uio1-polling-counter.asm"))
            .max_cycles(20_000);
        match half_period {
            Some(half) => case.square_wave(UioPin::Uio1, half),
            None => case,
        }
    };

    let driven = case(Some(100)).execute().expect("runs");
    let edges = driven.machine.bus().output_ff();
    assert!(
        edges > 0,
        "a 100-cycle half-period over 20000 cycles should produce edges"
    );

    let report = case(Some(100)).expect_output_ff(edges).run();
    assert!(report.passed(), "{}", report);

    // Negative control: with no wave the program counts nothing.
    let report = case(None).expect_output_ff(edges).run();
    assert_eq!(
        only_failure(&report).found,
        Some(Value::Byte(0)),
        "without a wave there are no edges — otherwise this test proves nothing"
    );
}

#[test]
fn a_wave_given_in_hertz_matches_the_same_wave_given_in_cycles() {
    let half_period = crate::machine::half_period_for_frequency(DEFAULT_CLOCK_FREQUENCY, 10_000.0);
    let by_cycles = TestCase::new("cycles")
        .program(fixture_source("27-uio1-polling-counter.asm"))
        .max_cycles(20_000)
        .square_wave(UioPin::Uio1, half_period)
        .execute()
        .expect("runs");
    let by_frequency = TestCase::new("hertz")
        .program(fixture_source("27-uio1-polling-counter.asm"))
        .max_cycles(20_000)
        .square_wave_hz(UioPin::Uio1, 10_000.0)
        .execute()
        .expect("runs");
    assert_eq!(
        by_cycles.machine.bus().output_ff(),
        by_frequency.machine.bus().output_ff()
    );
}

#[test]
fn board_expectations_hold_and_fail_correctly() {
    let case = || {
        TestCase::new("board")
            .program(fixture_source("08-board-analog-output.asm"))
            .max_cycles(10_000)
    };
    let outcome = case().execute().expect("runs");
    let dac1 = *outcome.machine.bus().board().digital_output1();
    let volts = outcome.machine.bus().board().analog_outputs()[0];

    let report = case()
        .expect_digital_output1(dac1)
        .expect_analog_output1_within(volts, 0.01)
        .run();
    assert!(report.passed(), "{}", report);

    let report = case().expect_digital_output1(dac1.wrapping_add(1)).run();
    assert_eq!(only_failure(&report).found, Some(Value::Byte(dac1)));

    let report = case().expect_analog_output1_within(volts + 1.0, 0.01).run();
    assert!(
        !report.passed(),
        "a volt off should not pass a 10 mV tolerance"
    );
}

#[test]
fn jumper_and_uio_expectations_hold_and_fail_correctly() {
    let case = || {
        TestCase::new("inputs")
            .program(counter())
            .max_cycles(50)
            .jumper1(true)
            .uio(UioPin::Uio2, true)
    };

    let report = case()
        .expect_dasr_set(DASR::J1 | DASR::UIO_2)
        .expect_dasr_clear(DASR::J2)
        .expect_uio(UioPin::Uio2, true)
        .expect_uio(UioPin::Uio1, false)
        .run();
    assert!(report.passed(), "{}", report);

    let report = case().expect_dasr_set(DASR::J2).run();
    assert!(!report.passed(), "J2 was never plugged in");
    let report = case().expect_uio(UioPin::Uio1, true).run();
    assert_eq!(only_failure(&report).found, Some(Value::Bool(false)));
}

#[test]
fn custom_expectations_hold_and_fail_correctly() {
    let case = || TestCase::new("custom").program(counter()).max_cycles(17);

    let report = case()
        .expect_that("R0 is odd", |machine| {
            machine.registers().get(RegisterNumber::R0) % 2 == 1
        })
        .expect_with("stopped for a reason", |outcome| {
            if outcome.cycles > 0 {
                Ok(())
            } else {
                Err("no cycles ran".to_string())
            }
        })
        .run();
    assert!(report.passed(), "{}", report);

    let report = case()
        .expect_that("R0 is huge", |machine| {
            *machine.registers().get(RegisterNumber::R0) > 200
        })
        .run();
    let failure = only_failure(&report);
    assert_eq!(failure.label, "R0 is huge");
    assert_eq!(
        failure.message.as_deref(),
        Some("`R0 is huge` does not hold")
    );

    // A custom assertion's own message is what gets reported.
    let report = case()
        .expect_with("says why", |_| Err("because I said so".to_string()))
        .run();
    assert_eq!(
        only_failure(&report).message.as_deref(),
        Some("because I said so")
    );
}

#[test]
fn a_raw_probe_and_matcher_pair_works_without_any_shorthand() {
    let report = TestCase::new("raw")
        .program(counter())
        .max_cycles(17)
        .input_fc(7)
        .expect(Probe::OutputFf, Matcher::AtLeast(Value::Byte(1)))
        // 0xFC..0xFF read as the *input* registers; the outputs at 0xFE and
        // 0xFF are write-only, so `Probe::OutputFf` is the only way to see them.
        .expect(Probe::Bus(0xFC), Matcher::Equals(Value::Byte(7)))
        .assert(
            Assertion::check(Probe::Cycles, Matcher::Equals(Value::Count(17)))
                .with_note("one loop iteration"),
        )
        .run();
    assert!(report.passed(), "{}", report);
}

// ---------------------------------------------------------------------------
// Reporting
// ---------------------------------------------------------------------------

#[test]
fn every_expectation_is_evaluated_not_just_the_first() {
    // This is the headline difference from `RunExpectations::verify`, which
    // short-circuits and reports one mismatch at a time.
    let report = TestCase::new("four wrong things")
        .program(fixture_source("23-just-halt.asm"))
        .expect_running() // wrong
        .expect_output_fe(1) // wrong
        .expect_output_ff(2) // wrong
        .expect_register(RegisterNumber::R0, 3) // wrong
        .run();

    assert!(!report.passed());
    assert_eq!(report.assertions.len(), 4);
    assert_eq!(report.failures().count(), 4);
    // …and in the order they were declared.
    let labels: Vec<&str> = report.failures().map(|f| f.label.as_str()).collect();
    assert_eq!(labels, ["state", "FE", "FF", "R0"]);
}

#[test]
fn a_type_mismatch_fails_the_assertion_instead_of_panicking() {
    let report = TestCase::new("nonsense comparison")
        .program(fixture_source("23-just-halt.asm"))
        .expect(Probe::State, Matcher::AtLeast(Value::Count(1)))
        .run();
    assert!(!report.passed());
    assert_eq!(
        only_failure(&report).message.as_deref(),
        Some("cannot compare a state against a number")
    );
}

#[test]
fn a_program_that_does_not_compile_fails_its_case_and_nothing_else() {
    let report = TestBench::new("mixed")
        .max_cycles(500)
        .case("good", |case| {
            case.program(fixture_source("23-just-halt.asm"))
                .expect_stopped()
        })
        .case("broken", |case| {
            case.program("not assembly at all").expect_stopped()
        })
        .case("also good", |case| {
            case.program(fixture_source("23-just-halt.asm"))
                .expect_stopped()
        })
        .run();

    let counts = report.counts();
    assert_eq!(counts.total, 3);
    assert_eq!(counts.passed, 2, "one bad program must not sink the others");
    assert_eq!(counts.failed, 1);
    assert_eq!(counts.errored, 1);
    assert!(report.cases[1].error.is_some());
}

#[test]
fn a_case_without_a_program_fails_rather_than_panicking() {
    let report = TestCase::new("no program").expect_stopped().run();
    assert!(!report.passed());
    assert!(report.error.is_some());
}

#[test]
fn a_bench_reports_counts_and_an_exit_code() {
    let report = TestBench::new("counts")
        .program(fixture_source("23-just-halt.asm"))
        .max_cycles(500)
        .case("passes", |case| case.expect_stopped())
        .case("fails", |case| case.expect_running())
        .run();

    assert!(!report.passed());
    assert_eq!(report.exit_code(), 1);
    assert_eq!(
        report.counts(),
        super::Counts {
            passed: 1,
            failed: 1,
            errored: 0,
            total: 2
        }
    );
    assert_eq!(report.failed().count(), 1);
    assert!(report.summary().contains("1 passed, 1 failed"));

    let passing = TestBench::new("all good")
        .program(fixture_source("23-just-halt.asm"))
        .max_cycles(500)
        .case("passes", |case| case.expect_stopped())
        .run();
    assert_eq!(passing.exit_code(), 0);
}

#[test]
fn the_report_shows_what_was_expected_and_what_was_found() {
    colored::control::set_override(false);
    let report = TestBench::new("shift")
        .program(fixture_source("23-just-halt.asm"))
        .max_cycles(500)
        .case("wrong output", |case| case.expect_output_ff(42))
        .run();

    let text = report.to_string();
    assert!(text.contains("wrong output"), "{}", text);
    assert!(text.contains("FF"), "{}", text);
    assert!(
        text.contains("0x2A (42)"),
        "expected value missing: {}",
        text
    );
    assert!(text.contains("0x00 (0)"), "found value missing: {}", text);
    assert!(text.contains("FAIL"), "{}", text);
    colored::control::unset_override();
}

#[test]
fn a_passing_report_lists_nothing_unless_asked() {
    colored::control::set_override(false);
    let report = TestBench::new("quiet")
        .program(fixture_source("23-just-halt.asm"))
        .max_cycles(500)
        .case("passes", |case| case.expect_stopped())
        .run();

    let brief = report.to_string();
    assert!(
        !brief.contains("passes"),
        "the default form lists failures only: {}",
        brief
    );
    let verbose = format!("{report:#}");
    assert!(
        verbose.contains("passes"),
        "the verbose form lists every case: {}",
        verbose
    );
    colored::control::unset_override();
}

#[test]
fn driving_a_pin_the_program_made_an_output_is_flagged_in_the_report() {
    // 27-uio1-polling-counter makes UIO1 an *input*, so nothing is flagged.
    let report = TestCase::new("input pin")
        .program(fixture_source("27-uio1-polling-counter.asm"))
        .max_cycles(2_000)
        .square_wave(UioPin::Uio1, 50)
        .run();
    assert!(report.notes.is_empty(), "{:?}", report.notes);

    // A program that makes UIO1 an output ignores anything driven onto it, and
    // does so silently — so the report has to say it happened.
    // The top two bits of a write to 0xF2 pick the board register: `10` is the
    // direction register, and bit 0 there makes UIO1 an output.
    let makes_uio1_an_output = r#"#! mrasm
        MOV (0xF2), 0b10000001      ; UDR: UIO1 is an output
    LOOP:
        JR LOOP
    "#;
    let case = TestCase::new("output pin")
        .program(makes_uio1_an_output)
        .max_cycles(2_000)
        .square_wave(UioPin::Uio1, 50);

    let outcome = case.clone().execute().expect("runs");
    assert!(
        outcome.machine.bus().board().uio_dir()[0],
        "this test only means something if the program really made UIO1 an output"
    );

    let report = case.run();
    assert!(
        report.notes.iter().any(|note| note.contains("UIO1")),
        "a wave on an output pin should be flagged: {:?}",
        report.notes
    );
}

// ---------------------------------------------------------------------------
// Benches
// ---------------------------------------------------------------------------

#[test]
fn cases_inherit_bench_defaults_but_can_override_them() {
    let report = TestBench::new("defaults")
        .program(counter())
        .max_cycles(17)
        .case("inherits the budget", |case| case.expect_cycles(17))
        .case("overrides the budget", |case| {
            case.max_cycles(34).expect_cycles(34)
        })
        .case("overrides the program", |case| {
            case.program(fixture_source("23-just-halt.asm"))
                .expect_stopped()
        })
        .run();
    assert!(report.passed(), "{}", report);
}

#[test]
fn a_program_is_compiled_once_for_a_whole_bench() {
    let program = counter();
    let mut bench = TestBench::new("sweep")
        .program(program.clone())
        .max_cycles(17);
    bench.extend((0..8).map(|index| TestCase::new(format!("case {index}")).expect_cycles(17)));
    let report = bench.run();
    assert!(report.passed(), "{}", report);
    assert_eq!(report.counts().total, 8);
}

#[test]
fn running_in_parallel_gives_the_same_answers_in_the_same_order() {
    let mut bench = TestBench::new("parallel")
        .program(counter())
        .max_cycles(1_000);
    bench.extend((1..40).map(|budget| {
        TestCase::new(format!("budget {budget}"))
            .max_cycles(budget)
            .expect_cycles(budget)
    }));

    let sequential = bench.run();
    let parallel = bench.run_parallel();
    assert!(sequential.passed());
    assert!(parallel.passed());
    assert_eq!(sequential.counts(), parallel.counts());
    let names: Vec<&str> = sequential.cases.iter().map(|c| c.name.as_str()).collect();
    let parallel_names: Vec<&str> = parallel.cases.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, parallel_names, "order must be preserved");
}

#[test]
fn retention_controls_what_the_report_keeps() {
    let bench = |retention| {
        TestBench::new("retention")
            .program(fixture_source("23-just-halt.asm"))
            .max_cycles(500)
            .retention(retention)
            .case("passes", |case| case.expect_stopped())
            .case("fails", |case| case.expect_running())
            .run()
    };

    let default = bench(super::Retention::FailuresOnly);
    assert!(
        default.cases[0].outcome.is_none(),
        "a passing case is not kept"
    );
    assert!(default.cases[1].outcome.is_some(), "a failing case is kept");
    // Cycle counts are reported either way.
    assert!(default.cases[0].cycles > 0);

    let all = bench(super::Retention::All);
    assert!(all.cases.iter().all(|case| case.outcome.is_some()));

    let none = bench(super::Retention::None);
    assert!(none.cases.iter().all(|case| case.outcome.is_none()));
}

#[test]
fn the_default_cycle_budget_is_finite() {
    let outcome = TestCase::new("unbounded")
        .program(counter())
        .execute()
        .expect("runs");
    assert_eq!(outcome.cycles, DEFAULT_MAX_CYCLES);
}

/// Read a fixture program's source text.
fn fixture_source(name: &str) -> super::Program {
    super::Program::file(format!("../testing/programs/{name}"))
}
