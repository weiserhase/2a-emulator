//! Which limits halt the machine, and which only warn.
//!
//! The Minirechner 2a halts when the PC or the SP points into the I/O area at
//! `0xF0` and above; nothing else (`reg8x8` in the schematics). The emulator
//! additionally supervises `*PROGRAMSIZE` and `*STACKSIZE`, and the assembler
//! looks for programs that reach into the stack area. Those are reported as
//! warnings, and only halt in strict mode.

use emulator_2a_lib::{
    compiler::Translator,
    machine::{Machine, RegisterNumber},
    parser::{AsmParser, Stacksize},
    testbench::prelude::*,
};

fn program(body: &str) -> String {
    format!("#! mrasm\n{}\n", body)
}

fn assembler_warnings(body: &str) -> Vec<AssemblerWarning> {
    let asm = AsmParser::parse(&program(body)).expect("program should parse");
    Translator::compile(&asm).warnings
}

fn strict() -> MachineConfig {
    MachineConfig {
        strict_supervision: true,
        ..MachineConfig::default()
    }
}

fn case(body: &str, config: MachineConfig) -> TestCase {
    TestCase::new("supervision")
        .program(program(body))
        .machine_config(config)
        .max_cycles(5_000)
}

/// Run `body` and keep the finished machine.
fn run(body: &str, config: MachineConfig) -> RunOutcome {
    case(body, config)
        .execute()
        .expect("program should compile")
}

fn pushes(n: usize) -> String {
    "    PUSH R0\n".repeat(n)
}

// ------------------------------------------------------------ assembler --

fn in_stack_area(last_address: u8, stack_bottom: u8) -> Vec<AssemblerWarning> {
    vec![AssemblerWarning::ProgramInStackArea {
        last_address,
        stack_bottom,
    }]
}

#[test]
fn a_program_below_the_stack_has_no_warning() {
    assert_eq!(assembler_warnings("    .ORG 0xDE\n    STOP"), vec![]);
}

#[test]
fn data_in_the_stack_area_is_a_warning_not_an_error() {
    assert_eq!(
        assembler_warnings("    STOP\n    .ORG 0xDF\nVAR:\n    .DB 1"),
        in_stack_area(0xDF, 0xDF)
    );
}

#[test]
fn a_long_instruction_crossing_into_the_stack_is_found() {
    // `LD R0, 5` is three bytes long: 0xDD, 0xDE and 0xDF.
    assert_eq!(
        assembler_warnings("    .ORG 0xDD\n    LD R0, 5"),
        in_stack_area(0xDF, 0xDF)
    );
}

#[test]
fn reserved_bytes_count_as_program() {
    assert_eq!(
        assembler_warnings("    .ORG 0xD0\n    .BYTE 0x20"),
        in_stack_area(0xEF, 0xDF)
    );
}

#[test]
fn larger_stacks_reserve_more() {
    assert_eq!(
        assembler_warnings("    *STACKSIZE 64\n    .ORG 0xAE\n    STOP"),
        vec![]
    );
    assert_eq!(
        assembler_warnings("    *STACKSIZE 64\n    .ORG 0xAF\n    STOP"),
        in_stack_area(0xAF, 0xAF)
    );
    assert_eq!(
        assembler_warnings("    *STACKSIZE 32\n    .ORG 0xCF\n    STOP"),
        in_stack_area(0xCF, 0xCF)
    );
}

#[test]
fn the_last_stacksize_directive_wins() {
    assert_eq!(
        assembler_warnings("    *STACKSIZE 0\n    .ORG 0xE0\n    STOP\n    *STACKSIZE 16"),
        in_stack_area(0xE0, 0xDF)
    );
}

#[test]
fn an_unlimited_or_unchanged_stack_is_not_checked() {
    assert_eq!(
        assembler_warnings("    *STACKSIZE 0\n    .ORG 0xEF\n    STOP"),
        vec![]
    );
    assert_eq!(
        assembler_warnings("    *STACKSIZE NOSET\n    .ORG 0xEF\n    STOP"),
        vec![]
    );
}

#[test]
fn the_warning_names_the_addresses() {
    let warning = assembler_warnings("    .ORG 0xE0\n    STOP")[0].to_string();
    assert!(warning.contains("0xE0"), "{}", warning);
    assert!(warning.contains("0xDF"), "{}", warning);
}

#[test]
fn a_run_returns_the_assembler_warnings() {
    let body = "    STOP\n    .ORG 0xE0\n    .DB 1";
    let outcome = run(body, MachineConfig::default());
    assert_eq!(outcome.assembler_warnings, in_stack_area(0xE0, 0xDF));
    let report = case(body, MachineConfig::default()).run();
    assert_eq!(report.assembler_warnings, in_stack_area(0xE0, 0xDF));
    assert!(report.to_string().contains("warning:"), "{}", report);
}

// -------------------------------------------------------------- runtime --

#[test]
fn a_stack_below_stacksize_warns_but_runs_on() {
    let body = format!("    LDSP 0xEF\n{}    STOP", pushes(17));
    let outcome = run(&body, MachineConfig::default());
    assert_eq!(outcome.state(), State::Stopped);
    assert_eq!(
        outcome.supervision_warnings(),
        [SupervisionWarning::StackPointerBelowStack {
            sp: 0xDE,
            stacksize: Stacksize::_16,
        }]
    );
    let report = case(&body, MachineConfig::default()).run();
    assert_eq!(report.supervision_warnings, outcome.supervision_warnings());
    assert!(report.to_string().contains("warning:"), "{}", report);
}

#[test]
fn a_stack_below_stacksize_halts_in_strict_mode() {
    let outcome = run(&format!("    LDSP 0xEF\n{}    STOP", pushes(17)), strict());
    assert_eq!(outcome.state(), State::ErrorStopped);
    assert_eq!(*outcome.machine.registers().get(RegisterNumber::R5), 0xDE);
    assert_eq!(outcome.supervision_warnings().len(), 1);
}

#[test]
fn each_kind_of_warning_is_reported_once() {
    let outcome = run(
        &format!("    LDSP 0xEF\n{}    STOP", pushes(20)),
        MachineConfig::default(),
    );
    assert_eq!(outcome.supervision_warnings().len(), 1);
}

#[test]
fn a_pc_beyond_programsize_warns_but_runs_on() {
    let body = "    *PROGRAMSIZE 2\n    NOP\n    NOP\n    NOP\n    STOP";
    let outcome = run(body, MachineConfig::default());
    assert_eq!(outcome.state(), State::Stopped);
    assert_eq!(
        outcome.supervision_warnings(),
        [SupervisionWarning::ProgramCounterBeyondProgram {
            pc: 0x03,
            programsize: 0x02,
        }]
    );
    assert_eq!(run(body, strict()).state(), State::ErrorStopped);
}

#[test]
fn the_hardware_limits_still_halt_without_strict_mode() {
    // SP 0 -> 0xFF: the first PUSH without LDSP.
    let outcome = run("    PUSH R0\n    STOP", MachineConfig::default());
    assert_eq!(outcome.state(), State::ErrorStopped);
    assert_eq!(*outcome.machine.registers().get(RegisterNumber::R5), 0xFF);

    // SP 0xEF -> 0xF0: one POP too many.
    let outcome = run(
        "    LDSP 0xEF\n    POP R0\n    STOP",
        MachineConfig::default(),
    );
    assert_eq!(outcome.state(), State::ErrorStopped);
    assert_eq!(*outcome.machine.registers().get(RegisterNumber::R5), 0xF0);
}

#[test]
fn a_reset_clears_the_warnings() {
    let asm = AsmParser::parse(&program(&format!("    LDSP 0xEF\n{}    STOP", pushes(17))))
        .expect("program should parse");
    let mut machine = Machine::new(MachineConfig::default());
    machine.load(Translator::compile(&asm));
    while machine.state() == State::Running {
        machine.trigger_key_clock();
    }
    assert_eq!(machine.supervision_warnings().len(), 1);
    machine.cpu_reset();
    assert!(machine.supervision_warnings().is_empty());
}

// ------------------------------------------------- where the stack starts --

/// Push a value, call a subroutine, pop the value back and write it to FF.
/// Together with the three-byte `LDSP` in front, the program occupies the
/// fifteen bytes 0x00 to 0x0E, the `RET` being the last.
const STACK_ROUND_TRIP: &str = "    LD R0, 0x42
    PUSH R0
    CALL SUB
    POP R1
    ST (0xFF), R1
    STOP
SUB:
    RET";

fn round_trip(stack_start: &str) -> RunOutcome {
    run(
        &format!("    LDSP {}\n{}", stack_start, STACK_ROUND_TRIP),
        MachineConfig::default(),
    )
}

fn assert_round_trip_works(outcome: &RunOutcome, stack_start: u8) {
    assert_eq!(outcome.state(), State::Stopped);
    assert_eq!(outcome.machine.bus().output_ff(), 0x42);
    assert_eq!(
        *outcome.machine.registers().get(RegisterNumber::R5),
        stack_start
    );
}

#[test]
fn a_stack_anywhere_between_program_and_stack_area_works_silently() {
    for (source, start) in [
        ("0xEF", 0xEF),
        ("0xE8", 0xE8),
        ("0xD0", 0xD0),
        ("0x80", 0x80),
        ("0x40", 0x40),
    ] {
        let outcome = round_trip(source);
        assert_round_trip_works(&outcome, start);
        assert_eq!(outcome.supervision_warnings(), [], "LDSP {}", source);
    }
}

#[test]
fn a_stack_starting_in_the_guard_below_the_stack_area_warns() {
    // 0xD1 to 0xDE is below the 16 bytes of the default stack. The program
    // still runs, since the real machine has no such limit.
    let outcome = round_trip("0xD5");
    assert_round_trip_works(&outcome, 0xD5);
    assert_eq!(
        outcome.supervision_warnings(),
        [SupervisionWarning::StackPointerBelowStack {
            sp: 0xD5,
            stacksize: Stacksize::_16,
        }]
    );
    // Starting at the lowest byte of the stack area leaves no room to push.
    let outcome = round_trip("0xDF");
    assert_round_trip_works(&outcome, 0xDF);
    assert_eq!(outcome.supervision_warnings().len(), 1);
}

#[test]
fn the_guard_follows_stacksize() {
    let run64 = |start: &str| {
        run(
            &format!("    *STACKSIZE 64\n    LDSP {}\n    STOP", start),
            MachineConfig::default(),
        )
    };
    assert_eq!(run64("0xB5").supervision_warnings(), []);
    assert_eq!(
        run64("0xA5").supervision_warnings(),
        [SupervisionWarning::StackPointerBelowStack {
            sp: 0xA5,
            stacksize: Stacksize::_64,
        }]
    );
}

#[test]
fn a_stack_inside_the_program_overwrites_it_and_warns() {
    // A stack at 0x10 pushes onto 0x0F, right behind the program, which is
    // harmless. The CALL then pushes onto 0x0E, the `RET` of the subroutine,
    // and returns into garbage, just as it would on the real machine.
    let outcome = round_trip("0x10");
    assert_eq!(outcome.state(), State::ErrorStopped);
    // The return address 0x09 (the `POP` behind the CALL) replaced the `RET`.
    assert_eq!(outcome.machine.bus().memory()[0x0E], 0x09);
    assert_eq!(
        outcome.supervision_warnings()[0],
        SupervisionWarning::StackPointerInProgram {
            sp: 0x0E,
            programsize: 0x0F,
        }
    );

    // A stack at 0x02 overwrites the already executed `LDSP` and happens to
    // survive. The emulator still warns.
    let outcome = round_trip("0x02");
    assert_round_trip_works(&outcome, 0x02);
    assert_eq!(outcome.machine.bus().memory()[0x01], 0x42);
    assert!(outcome
        .supervision_warnings()
        .iter()
        .any(|w| matches!(w, SupervisionWarning::StackPointerInProgram { .. })));
}

#[test]
fn a_stack_inside_the_program_halts_in_strict_mode() {
    let outcome = run(&format!("    LDSP 0x10\n{}", STACK_ROUND_TRIP), strict());
    assert_eq!(outcome.state(), State::ErrorStopped);
    // Halted by the CALL, before it overwrote the `RET` (0x17) at 0x0E.
    assert_eq!(*outcome.machine.registers().get(RegisterNumber::R5), 0x0E);
    assert_eq!(outcome.machine.bus().memory()[0x0E], 0x17);
}

#[test]
fn a_stack_wrapping_below_zero_halts_like_the_hardware() {
    // 0x00 - 1 = 0xFF lies in the I/O area.
    for start in ["0x00", "0x01"] {
        let outcome = round_trip(start);
        assert_eq!(outcome.state(), State::ErrorStopped, "LDSP {}", start);
        assert_eq!(*outcome.machine.registers().get(RegisterNumber::R5), 0xFF);
    }
}

#[test]
fn a_stack_in_the_io_area_halts_right_at_ldsp() {
    // 0xF0 to 0xFF are the peripherals (and the MR2DA2 at 0xF0 to 0xF3). The
    // hardware halts as soon as SP points there, before a single push.
    for (source, start) in [
        ("0xF0", 0xF0),
        ("0xF3", 0xF3),
        ("0xF8", 0xF8),
        ("0xFF", 0xFF),
    ] {
        let outcome = round_trip(source);
        assert_eq!(outcome.state(), State::ErrorStopped, "LDSP {}", source);
        let registers = outcome.machine.registers();
        assert_eq!(*registers.get(RegisterNumber::R5), start);
        // The PC stands right behind the three-byte LDSP.
        assert_eq!(*registers.get(RegisterNumber::R3), 0x03);
        assert_eq!(outcome.machine.bus().output_ff(), 0x00);
        assert_eq!(outcome.supervision_warnings(), [], "LDSP {}", source);
    }
}

#[test]
fn a_computed_stack_pointer_in_the_io_area_halts_as_well() {
    let outcome = run(
        "    LD R0, 0xF5\n    LDSP R0\n    STOP",
        MachineConfig::default(),
    );
    assert_eq!(outcome.state(), State::ErrorStopped);
    assert_eq!(*outcome.machine.registers().get(RegisterNumber::R5), 0xF5);
}
