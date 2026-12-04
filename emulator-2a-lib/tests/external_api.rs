//! The testbench, used exactly the way a separate crate would use it.
//!
//! An integration test links `emulator_2a_lib` as an external crate, so this
//! file can only reach what is genuinely public. That is the point: if
//! something a testbench author needs is not exported, this stops compiling.
//!
//! It doubles as the worked example. A grading harness for a course looks like
//! `grades_a_submission` below, with `Program::file` pointed at the submission.

use emulator_2a_lib::testbench::prelude::*;

/// Reads a 16-bit value from FE/FF, shifts it left by one, and writes it back.
const SHIFT16: &str = r#"#! mrasm
    LD R0, (0xFE)
    LD R1, (0xFF)
    LSL R0
    RLC R1
    ST (0xFE), R0
    ST (0xFF), R1
    STOP
"#;

#[test]
fn a_single_case_reads_end_to_end() {
    let report = TestCase::new("shifts 0x1234 to 0x2468")
        .program(SHIFT16)
        .input_u16(0x1234)
        .max_cycles(1_000)
        .expect_stopped()
        .expect_output_u16(0x2468)
        .expect_cycles_at_most(500)
        .run();

    assert!(report.passed(), "{}", report);
}

#[test]
fn grades_a_submission() {
    let mut bench = TestBench::new("shift16")
        .program(SHIFT16)
        .max_cycles(10_000);

    //                        input   expected
    for &(input, expected) in &[
        (0x0000u16, 0x0000u16),
        (0x0001, 0x0002),
        (0x1234, 0x2468),
        (0x00FF, 0x01FE), // carry across the byte boundary
        (0x8000, 0x0000), // the top bit falls off
        (0xFFFF, 0xFFFE),
    ] {
        bench.add(
            TestCase::new(format!("{:#06X}", input))
                .input_u16(input)
                .expect_stopped()
                .expect_output_u16(expected),
        );
    }

    let report = bench.run();
    assert!(report.passed(), "{}", report);
    assert_eq!(report.counts().total, 6);
    assert_eq!(report.exit_code(), 0);
}

/// The discipline the design notes insist on: a harness that never reports
/// anything is worthless. Check this one against a program that is wrong.
#[test]
fn the_harness_actually_catches_a_wrong_program() {
    // Copies its input straight through instead of shifting it.
    const COPY: &str = r#"#! mrasm
        LD R0, (0xFE)
        LD R1, (0xFF)
        ST (0xFE), R0
        ST (0xFF), R1
        STOP
    "#;

    let mut bench = TestBench::new("shift16 against a copy program")
        .program(COPY)
        .max_cycles(10_000);
    for input in [0x0001u16, 0x1234, 0x00FF, 0xFFFF] {
        bench.add(
            TestCase::new(format!("{:#06X}", input))
                .input_u16(input)
                .expect_stopped()
                .expect_output_u16(input.wrapping_shl(1)),
        );
    }

    let report = bench.run();
    assert!(
        !report.passed(),
        "the harness failed to notice a program that does not shift"
    );
    assert_eq!(report.counts().failed, 4);
    assert_eq!(report.exit_code(), 1);
}

#[test]
fn an_exhaustive_sweep_is_affordable() {
    let program = Program::source(SHIFT16);
    let mut bench = TestBench::new("every 12-bit input")
        .program(program)
        .max_cycles(1_000);
    bench.extend((0u16..=0x0FFF).map(|input| {
        TestCase::new(format!("{:#06X}", input))
            .input_u16(input)
            .expect_output_u16(input.wrapping_shl(1))
    }));

    let report = bench.run_parallel();
    assert!(report.passed(), "{}", report);
    assert_eq!(report.counts().total, 0x1000);
}

#[test]
fn a_signal_that_changes_during_the_run() {
    // Polls UIO1 and counts rising edges into FF.
    let counter = Program::file("../testing/programs/27-uio1-polling-counter.asm");

    let with_a_wave = TestCase::new("counts edges")
        .program(counter.clone())
        .square_wave(UioPin::Uio1, 100)
        .max_cycles(20_000)
        .execute()
        .expect("the fixture compiles and runs");
    let edges = with_a_wave.machine.bus().output_ff();
    assert!(edges > 0, "a driven wave should produce edges");

    let report = TestCase::new("counts edges")
        .program(counter)
        .square_wave_hz(UioPin::Uio1, 18_432.0)
        .max_cycles(20_000)
        .expect_output_ff(edges)
        .expect_running()
        .run();
    assert!(report.passed(), "{}", report);
}

#[test]
fn everything_a_testbench_asserts_on_is_reachable_from_outside() {
    // Not a behavioural test — a compile-time check that the whole vocabulary
    // is public. If any of this stops resolving, the API has regressed.
    let _ = TestCase::new("vocabulary")
        .program(SHIFT16)
        .machine_config(MachineConfig::default())
        .step_mode(StepMode::Real)
        .clock(DEFAULT_CLOCK_FREQUENCY)
        .inputs(1, 2, 3, 4)
        .digital_input1(5)
        .analog_input1(1.0)
        .analog_input2(2.0)
        .temp(3.0)
        .jumper1(true)
        .jumper2(false)
        .uio(UioPin::Uio1, true)
        .input_fc_at(10, 9)
        .input_fd_at(10, 9)
        .input_fe_at(10, 9)
        .input_ff_at(10, 9)
        .digital_input1_at(10, 9)
        .analog_input1_at(10, 1.0)
        .analog_input2_at(10, 1.0)
        .temp_at(10, 1.0)
        .jumper1_at(10, true)
        .jumper2_at(10, true)
        .uio_at(10, UioPin::Uio2, true)
        .key_interrupt_at(20)
        .key_interrupts_every(50)
        .cpu_reset_at(30)
        .master_reset_at(40)
        .key_continue_at(50)
        .on(Schedule::every(7).from(10).until(90), Stimulus::CpuReset)
        .at(60, Stimulus::custom("poke R0", |_machine| {}))
        .square_wave(UioPin::Uio1, 10)
        .square_wave_hz(UioPin::Uio2, 1_000.0)
        .drive(UioPin::Uio3, SquareWave::new(5).starting_high())
        .max_cycles(1_000)
        .keep_running_when_halted()
        .stop_when("never", |_machine, _cycles| false)
        .expect_state(State::Stopped)
        .expect_running()
        .expect_stopped()
        .expect_error_stopped()
        .expect_halted()
        .expect_output_fe(1)
        .expect_output_ff(2)
        .expect_output(1, 2)
        .expect_output_u16(0x0201)
        .expect_register(RegisterNumber::R0, 1)
        .expect_pc(2)
        .expect_stack_pointer(0xEF)
        .expect_carry(true)
        .expect_zero(false)
        .expect_negative(false)
        .expect_interrupts_enabled(true)
        .expect_flags(Flags::CARRY_FLAG)
        .expect_memory(0x20, 1)
        .expect_memory_range(0x20, &[1, 2])
        .expect_stack_depth(0xEF, 0)
        .expect_cycles(1)
        .expect_cycles_at_most(2)
        .expect_cycles_at_least(0)
        .expect_cycles_between(0, 2)
        .expect_digital_output1(0)
        .expect_digital_output2(0)
        .expect_analog_output1_within(0.0, 0.1)
        .expect_analog_output2_within(0.0, 0.1)
        .expect_dasr_set(DASR::J1)
        .expect_dasr_clear(DASR::J2)
        .expect_daisr_set(DAISR::SOURCE)
        .expect_daicr_set(DAICR::IE)
        .expect_misr_set(MISR::KEY_INTERRUPT_REQUEST_ACTIVE)
        .expect_misr_clear(MISR::KEY_INTERRUPT_REQUEST_ACTIVE)
        .expect_uio(UioPin::Uio1, true)
        .expect_uio_is_output(UioPin::Uio1, false)
        .expect_fan_rpm_between(0, 10_000)
        .expect_bus(0xFC, 1)
        .expect(Probe::Cycles, Matcher::AtMost(Value::Count(10)))
        .expect_that("always", |_machine| true)
        .expect_with("always", |_outcome| Ok(()));
}

#[test]
fn a_program_that_does_not_compile_is_a_failing_case_not_a_panic() {
    let report = TestCase::new("nonsense")
        .program("this is not assembly")
        .expect_stopped()
        .run();
    assert!(!report.passed());
    assert!(report.error.is_some());

    // A compiler abort — a backward `.ORG` — is caught the same way.
    let report = TestCase::new("backward org")
        .program(
            r#"#! mrasm
                .ORG 10
                CLR R0
                .ORG 0
                CLR R1
            "#,
        )
        .expect_stopped()
        .run();
    assert!(!report.passed());
    assert!(report.error.is_some(), "a compiler abort must be caught");
}

#[test]
fn a_failing_report_says_what_was_expected_and_what_was_found() {
    colored::control::set_override(false);
    let report = TestBench::new("readable")
        .program(SHIFT16)
        .max_cycles(1_000)
        .case("wrong expectation", |case| {
            case.input_u16(0x0001).expect_output_u16(0x00FF)
        })
        .run();

    let text = report.to_string();
    assert!(text.contains("wrong expectation"), "{}", text);
    assert!(text.contains("expected"), "{}", text);
    assert!(text.contains("found"), "{}", text);
    colored::control::unset_override();
}
