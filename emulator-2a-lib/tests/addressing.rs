//! `DEC` with a memory destination, and the indirect `JMP (adr)`.
//!
//! Both instructions exist in the Minirechner 2a microprogram but used to be
//! unreachable from assembly: `DEC` panicked in the compiler for anything but a
//! register, and `JMP` only accepted a label. These tests pin down the encoding
//! against the instruction table in `mr2a-Mikroprogrammsatz-4.1`, and the
//! runtime behaviour against the microprogram of area 5 and area 15.

// Opcodes are grouped by their fields, `0b0101_11_11` being opcode, mode and
// register, which is how the instruction table prints them.
#![allow(clippy::unusual_byte_groupings)]

use emulator_2a_lib::{compiler::Translator, parser::AsmParser, testbench::prelude::*};

/// Assemble `source` and return the bytes it compiles to.
fn assemble(source: &str) -> Vec<u8> {
    let program = format!("#! mrasm\n{}\n", source);
    let parsed = AsmParser::parse(&program).expect("program should parse");
    Translator::compile(&parsed).bytes().copied().collect()
}

/// Run `program` to completion and return the report, asserting it stopped.
fn run(name: &str, program: &str) -> CaseReport {
    let report = TestCase::new(name)
        .program(program)
        .max_cycles(5_000)
        .expect_stopped()
        .run();
    assert!(report.passed(), "{}", report);
    report
}

// ---------------------------------------------------------------- encoding --

#[test]
fn dec_encodes_every_addressing_mode() {
    // 0101.md.rd, with the address byte appended for `(adr)`.
    assert_eq!(assemble("    DEC R0"), [0b0101_00_00]);
    assert_eq!(assemble("    DEC R2"), [0b0101_00_10]);
    assert_eq!(assemble("    DEC (R0)"), [0b0101_01_00]);
    assert_eq!(assemble("    DEC (R1+)"), [0b0101_10_01]);
    assert_eq!(assemble("    DEC ((R2+))"), [0b0101_11_10]);
    assert_eq!(assemble("    DEC (0xFF)"), [0b0101_11_11, 0xFF]);
}

#[test]
fn dec_memory_is_dec_of_the_pc_double_indirect() {
    // `DEC (adr)` is `DEC ((PC+))`, so register and mode are both `11`.
    assert_eq!(assemble("    DEC (0x50)"), [0b0101_11_11, 0x50]);
}

#[test]
fn jmp_indirect_encodes_as_mov_pc_from_memory() {
    // `JMP (adr)` is `MOV PC, (adr)`: 1111.11.11 adr 0001.00.11.
    assert_eq!(
        assemble("    JMP (0x50)"),
        [0b1111_11_11, 0x50, 0b0001_00_11]
    );
    assert_eq!(
        assemble("    MOV PC, (0x50)"),
        assemble("    JMP (0x50)"),
        "JMP (adr) must assemble exactly like the MOV it stands for"
    );
}

#[test]
fn jmp_through_a_register_encodes_as_mov_pc_from_that_register() {
    assert_eq!(assemble("    JMP (R0)"), [0b1111_01_00, 0b0001_00_11]);
}

#[test]
fn jmp_to_a_label_is_unchanged() {
    // Regression: the absolute jump must keep using the constant mode.
    assert_eq!(
        assemble("T:\n    JMP T"),
        [0b1111_10_11, 0x00, 0b0001_00_11]
    );
}

#[test]
fn labels_resolve_inside_both_new_operands() {
    // The label collector has to look into the memory operand of DEC and JMP,
    // otherwise these fail as undefined labels.
    assert_eq!(
        assemble("    DEC (C)\n    STOP\nC:\n    .DB 5"),
        [0b0101_11_11, 0x03, 0x01, 0x05]
    );
    assert_eq!(
        assemble("    JMP (P)\nP:\n    .DB 9"),
        [0b1111_11_11, 0x03, 0b0001_00_11, 0x09]
    );
}

#[test]
fn dec_rejects_a_constant_destination() {
    // A constant cannot be written back to, so `DEC 5` is not an instruction.
    // It used to parse and then panic inside the compiler.
    let program = "#! mrasm\n    DEC 5\n";
    assert!(AsmParser::parse(program).is_err());
}

// --------------------------------------------------------------- behaviour --

#[test]
fn dec_memory_decrements_the_cell_in_place() {
    let check = TestCase::new("cell went from 5 to 4")
        .program("#! mrasm\n    DEC (0x50)\n    STOP\n    .ORG 0x50\n    .DB 5\n")
        .max_cycles(5_000)
        .expect_stopped()
        .expect_memory(0x50, 4)
        .run();
    assert!(check.passed(), "{}", check);
}

#[test]
fn dec_memory_accepts_a_label() {
    let check = TestCase::new("DEC (CELL)")
        .program("#! mrasm\n    DEC (CELL)\n    STOP\n    .ORG 0x50\nCELL:\n    .DB 5\n")
        .max_cycles(5_000)
        .expect_stopped()
        .expect_memory(0x50, 4)
        .run();
    assert!(check.passed(), "{}", check);
}

#[test]
fn dec_indirect_uses_the_register_as_a_pointer() {
    let check = TestCase::new("DEC (R0)")
        .program("#! mrasm\n    LD R0, 0x50\n    DEC (R0)\n    STOP\n    .ORG 0x50\n    .DB 5\n")
        .max_cycles(5_000)
        .expect_stopped()
        .expect_memory(0x50, 4)
        .expect_register(RegisterNumber::R0, 0x50)
        .run();
    assert!(check.passed(), "{}", check);
}

#[test]
fn dec_post_increment_advances_the_register() {
    let check = TestCase::new("DEC (R0+)")
        .program("#! mrasm\n    LD R0, 0x50\n    DEC (R0+)\n    STOP\n    .ORG 0x50\n    .DB 5\n")
        .max_cycles(5_000)
        .expect_stopped()
        .expect_memory(0x50, 4)
        .expect_register(RegisterNumber::R0, 0x51)
        .run();
    assert!(check.passed(), "{}", check);
}

#[test]
fn dec_double_indirect_follows_the_pointer() {
    // 0x50 holds the address 0x60, and the cell at 0x60 is the one decremented.
    let check = TestCase::new("DEC ((R0+))")
        .program(
            "#! mrasm\n    LD R0, 0x50\n    DEC ((R0+))\n    STOP\n\
             \n    .ORG 0x50\n    .DB 0x60\n    .ORG 0x60\n    .DB 5\n",
        )
        .max_cycles(5_000)
        .expect_stopped()
        .expect_memory(0x60, 4)
        .expect_memory(0x50, 0x60)
        .expect_register(RegisterNumber::R0, 0x51)
        .run();
    assert!(check.passed(), "{}", check);
}

#[test]
fn dec_memory_sets_the_flags_from_the_result() {
    let check = TestCase::new("DEC (adr) reaching zero")
        .program("#! mrasm\n    DEC (0x50)\n    STOP\n    .ORG 0x50\n    .DB 1\n")
        .max_cycles(5_000)
        .expect_stopped()
        .expect_memory(0x50, 0)
        .expect_zero(true)
        .expect_negative(false)
        .run();
    assert!(check.passed(), "{}", check);
}

#[test]
fn dec_register_still_works() {
    // Regression: the register form kept its old encoding and behaviour.
    let check = TestCase::new("DEC R0")
        .program("#! mrasm\n    LD R0, 5\n    DEC R0\n    STOP\n")
        .max_cycles(5_000)
        .expect_stopped()
        .expect_register(RegisterNumber::R0, 4)
        .run();
    assert!(check.passed(), "{}", check);
}

#[test]
fn jmp_indirect_jumps_through_the_memory_cell() {
    // The cell at 0x50 holds 0x60, so execution must continue at 0x60 and
    // never reach the 0xEE store that follows the jump.
    let check = TestCase::new("JMP (0x50)")
        .program(
            "#! mrasm\n    JMP (0x50)\n    LD R0, 0xEE\n    ST (0xFF), R0\n    STOP\n\
             \n    .ORG 0x50\n    .DB 0x60\n\
             \n    .ORG 0x60\n    LD R0, 0x42\n    ST (0xFF), R0\n    STOP\n",
        )
        .max_cycles(5_000)
        .expect_stopped()
        .expect_output_ff(0x42)
        .run();
    assert!(check.passed(), "{}", check);
}

#[test]
fn jmp_to_a_label_still_jumps_absolutely() {
    // Regression for the unchanged form.
    let check = TestCase::new("JMP TARGET")
        .program(
            "#! mrasm\n    JMP TARGET\n    LD R0, 0xEE\n    ST (0xFF), R0\n    STOP\n\
             \n    .ORG 0x60\nTARGET:\n    LD R0, 0x42\n    ST (0xFF), R0\n    STOP\n",
        )
        .max_cycles(5_000)
        .expect_stopped()
        .expect_output_ff(0x42)
        .run();
    assert!(check.passed(), "{}", check);
}

#[test]
fn jmp_indirect_is_a_jump_table() {
    // What the indirect jump is actually for: pick one of several targets at
    // run time by writing the address into the cell first.
    for (selector, expected) in [(0x60u8, 0x42u8), (0x70, 0x99)] {
        let program = format!(
            "#! mrasm\n    LD R0, {selector:#04X}\n    ST (0x50), R0\n    JMP (0x50)\n    STOP\n\
             \n    .ORG 0x60\n    LD R0, 0x42\n    ST (0xFF), R0\n    STOP\n\
             \n    .ORG 0x70\n    LD R0, 0x99\n    ST (0xFF), R0\n    STOP\n"
        );
        let check = TestCase::new("jump table")
            .program(program.as_str())
            .max_cycles(5_000)
            .expect_stopped()
            .expect_output_ff(expected)
            .run();
        assert!(check.passed(), "selector {:#04X}: {}", selector, check);
    }
}

// ------------------------------------------------------------------ timing --

/// Cycles the program needs, minus what a program of only `STOP` needs: the
/// reset, and fetching the trailing `STOP`.
fn cycles_without_stop(name: &str, program: &str) -> usize {
    run(name, program).cycles - run("STOP only", "#! mrasm\n    STOP\n").cycles
}

#[test]
fn dec_takes_the_documented_number_of_cycles() {
    // `mr2a-Mikroprogrammsatz-4.1`, area 5: DEC dest {3/7/8/10}.
    let base = "#! mrasm\n    LD R0, 0x50\n";
    let setup = cycles_without_stop("LD only", &format!("{base}    STOP\n"));

    let cases = [
        ("DEC R0", 3),
        ("DEC (R0)", 7),
        ("DEC (R0+)", 8),
        ("DEC ((R0+))", 10),
        ("DEC (0x50)", 10),
    ];
    for (instruction, expected) in cases {
        let program = format!("{base}    {instruction}\n    STOP\n    .ORG 0x50\n    .DB 0x60\n");
        let measured = cycles_without_stop(instruction, &program) - setup;
        assert_eq!(
            measured, expected,
            "{instruction} should take {expected} cycles, took {measured}"
        );
    }
}

#[test]
fn jmp_takes_the_documented_number_of_cycles() {
    // The instruction table gives 8 cycles for `JMP label` and 10 for
    // `JMP (adr)`, the extra two being the wait state of the second RAM read.
    let absolute = cycles_without_stop(
        "JMP label",
        "#! mrasm\n    JMP T\n    .ORG 0x60\nT:\n    STOP\n",
    );
    let indirect = cycles_without_stop(
        "JMP (adr)",
        "#! mrasm\n    JMP (0x50)\n    .ORG 0x50\n    .DB 0x60\n    .ORG 0x60\n    STOP\n",
    );
    assert_eq!(absolute, 8);
    assert_eq!(indirect, 10);
}
