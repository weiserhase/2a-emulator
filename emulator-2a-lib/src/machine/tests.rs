use proptest::prelude::*;

use std::fs::read_to_string;

use super::*;
use crate::{
    compiler::Translator,
    parser::{self, Asm, AsmParser, Line, Programsize, Register},
    runner::{RunExpectationsBuilder, RunnerConfigBuilder},
};

macro_rules! run {
    {
        path = $path:literal;
        config = $with:expr;
        expect = $expectation:expr;
    } => {
        let program = read_to_string($path).expect("Failed to read program");
        let expectation = $expectation.build().expect("Failed to create expectations");
        let runner = $with.with_program(&program).build().expect("RunConfig creation failed");
        let result = runner.run().expect("Failed to parse program");
        if let Err(why) = expectation.verify(&result) {
            panic!(" -> Test failed: {}", why)
        }
    }
}

macro_rules! compile {
    { $program:expr } => {
        {
            let asm = AsmParser::parse($program).expect("Failed to parse program");
            Translator::compile(&asm)
        }
    }
}

macro_rules! load {
    { $program:literal } => {
        {
            let mut machine = Machine::new(MachineConfig::default());
            machine.load(compile!($program));
            machine
        }
    }
}

macro_rules! verify_ram {
    { $machine:expr, $bytes:expr } => {
        let bytes: &[u8] = $bytes;
        for (idx, byte) in bytes.iter().enumerate() {
            dbg!(idx, byte);
            assert_eq!($machine.bus().read(idx as u8), *byte, "Byte mismatch at position: {}", idx)
        }
    }
}

proptest! {
    #[test]
    fn step_mode_is_never_reset(starting_step_mode: StepMode) {
        let mut machine = Machine::new(MachineConfig::default());
        machine.step_mode = starting_step_mode;
        machine.cpu_reset();
        assert_eq!(machine.step_mode(), starting_step_mode);
        machine.master_reset();
        assert_eq!(machine.step_mode(), starting_step_mode);
    }

    #[test]
    fn key_edge_interrupts_work(interrupt_cycle in 50_usize..=100) {
        // To make sure, that the interrupt firing works independent of the cycle, fuzz!
        // The setup takes about 40 cycles, fire the interrupt in
        // the upcoming 50-100 cycles and leave 50 cycles for the ISR
        run! {
            path = "../testing/programs/12-simple-key-interrupt-check.asm";
            config = RunnerConfigBuilder::default()
                .with_max_cycles(150)
                .with_interrupts([interrupt_cycle]);
            expect = RunExpectationsBuilder::default()
                .expect_state(State::ErrorStopped)
                .expect_output_ff(1);
        }
    }

    #[test]
    fn key_interrupt_is_set_in_misr_correctly(interrupt_cycle in 500_usize..=550) {
        run! {
            path = "../testing/programs/13-misr-testing-during-key-interrupts.asm";
            config = RunnerConfigBuilder::default()
                .with_max_cycles(1000)
                .with_interrupts([interrupt_cycle]);
            expect = RunExpectationsBuilder::default()
                .expect_output_ff(0);
        }
    }

    #[test]
    fn tst_only_alters_flag_register(reg: Register, reg_val: u8) {
        // Initialize everything
        let asm = Asm {
            comment_after_shebang: None,
            lines: vec![ Line::Instruction(parser::Instruction::Tst(reg), None) ],
        };
        let compiled = Translator::compile(&asm);
        let mut machine = Machine::new(MachineConfig::default());
        machine.load(compiled);
        // The CPU is held in reset for a few clocks after the load, and the
        // reset clears the registers. Set them once the first word runs.
        while *machine.microprogram_word() != MicroprogramRam::CONTENT[0] {
            machine.raw_mut().trigger_clock_edge();
        }
        // Set the registers to some value
        machine.raw_mut().registers_mut().set(RegisterNumber::R0, reg_val);
        machine.raw_mut().registers_mut().set(RegisterNumber::R1, reg_val);
        machine.raw_mut().registers_mut().set(RegisterNumber::R2, reg_val);
        // Run the `TST` until we reach the end
        while machine.state() == State::Running {
            machine.trigger_key_clock();
        }
        // Assert none of the other registers changed
        assert_eq!(*machine.registers().get(RegisterNumber::R0), reg_val, "R0 changed");
        assert_eq!(*machine.registers().get(RegisterNumber::R1), reg_val, "R1 changed");
        assert_eq!(*machine.registers().get(RegisterNumber::R2), reg_val, "R2 changed");
    }

    #[test]
    fn tst_sets_flags_correctly(reg: Register, reg_val: u8) {
        // Initialize everything
        let asm = Asm {
            comment_after_shebang: None,
            lines: vec![ Line::Instruction(parser::Instruction::Tst(reg), None) ],
        };
        println!("Program:\n'''\n{}\n'''", asm);
        let compiled = Translator::compile(&asm);
        let mut machine = Machine::new(MachineConfig::default());
        println!("Code:\n'''\n{}\n'''", compiled);
        machine.load(compiled);
        // The CPU is held in reset for a few clocks after the load, and the
        // reset clears the registers. Set them once the first word runs.
        while *machine.microprogram_word() != MicroprogramRam::CONTENT[0] {
            machine.raw_mut().trigger_clock_edge();
        }
        // Set some register to some value
        machine.raw_mut().registers_mut().set(reg.into(), reg_val);
        println!("Registers: {:#?}", machine.registers());
        // Run the `TST` until we reach the end
        while machine.state() == State::Running {
            machine.trigger_key_clock();
        }
        // The following is not useful for R3, since R3 is the PC
        if reg != Register::R3 {
            // Assert that the flag register changed to correct values
            println!("Flags: {:#?}", machine.registers().flags());
            assert_eq!(machine.registers().carry_flag(), false, "Carry flag wrong");
            assert_eq!(
                machine.registers().negative_flag(),
                reg_val & 0b1000_0000 == 0b1000_0000,
                "Negative flag wrong"
            );
            assert_eq!(machine.registers().zero_flag(), reg_val == 0, "Zero flag wrong");
        }
    }
}

// XXX: Not supported yet
// #[test]
// fn org_assembly_instruction_works() {
//     let machine = load! {
//         r#"#! mrasm
//             .ORG 1
//             STOP
//             STOP
//             .ORG 2
//             .DB 0x42
//         "#
//     };
//     // The first byte has to be zero, since we start an ORG 1
//     assert_eq!(machine.bus().read(0), 0);
//     // The next byte is the STOP instruction
//     assert_eq!(machine.bus().read(1), 1);
//     // The last step was overwritten by the .DB
//     assert_eq!(machine.bus().read(2), 0x42);
//     assert_eq!(machine.bus().read(3), 0);
// }

#[test]
fn org_assembly_instruction_works() {
    let machine = load! {
        r#"#! mrasm
            .ORG 1
            STOP
            STOP
            .ORG 4
            .DB 0x42
        "#
    };
    // The first byte has to be zero, since we start an ORG 1
    // The next two byte are the STOP instructions
    verify_ram!(machine, &[0, 1, 1, 0, 0x42, 0]);
}

#[test]
fn tst_compiles_correctly() {
    // TST R0
    let tst_r0 = load! {
        r#"#! mrasm
            TST R0
        "#
    };
    verify_ram!(tst_r0, &[0b0100_1000]);
    // TST R1
    let tst_r1 = load! {
        r#"#! mrasm
            TST R1
        "#
    };
    verify_ram!(tst_r1, &[0b0100_1001]);
    // TST R2
    let tst_r2 = load! {
        r#"#! mrasm
            TST R2
        "#
    };
    verify_ram!(tst_r2, &[0b0100_1010]);
    // TST R3
    let tst_r3 = load! {
        r#"#! mrasm
            TST R3
        "#
    };
    verify_ram!(tst_r3, &[0b0100_1011]);
}

#[test]
fn byte_assembly_instruction_works() {
    let machine = load! {
        r#"#! mrasm
            .BYTE 2
            STOP
            .BYTE 2
            .DB 0x57
            .BYTE 1
            STOP
        "#
    };
    verify_ram!(machine, &[0, 0, 1, 0, 0, 0x57, 0, 1, 0]);
}

#[test]
fn define_byte_instruction_works() {
    let machine = load! {
        r#"#! mrasm
            .ORG 1
            .DB 1, 2, 3, 4, 5, 6, 7, 8
            STOP
            .DB 0x99
        "#
    };
    verify_ram!(machine, &[0, 1, 2, 3, 4, 5, 6, 7, 8, 1, 0x99]);
}

#[test]
fn equ_instruction_works() {
    run! {
        path = "../testing/programs/14-use-equ-instruction.asm";
        config = RunnerConfigBuilder::default()
            .with_max_cycles(1000);
        expect = RunExpectationsBuilder::default()
            .expect_output_ff(42)
            .expect_output_fe(42)
            .expect_state(State::ErrorStopped);
    }
}

#[test]
fn ram_is_reset_on_program_load() {
    let mut machine = Machine::new(MachineConfig::default());
    // This takes up some bytes
    let program_1 = r#"#! mrasm
        LOOP:
            INC R0
            JR LOOP
        "#;
    // This will only be one byte, thus overwriting only the INC R0
    let program_2 = r#"#! mrasm
            NOP
        "#;
    let asm = AsmParser::parse(program_1).unwrap();
    let bytes = Translator::compile(&asm);
    machine.load(bytes);
    // Second byte is non-zero
    assert_ne!(machine.bus().read(1), 0);
    let asm = AsmParser::parse(program_2).unwrap();
    let bytes = Translator::compile(&asm);
    machine.load(bytes);
    // Second byte should be zero again
    assert_eq!(machine.bus().read(1), 0);
}

#[test]
fn programsize_default_works() {
    let program = r#"#! mrasm"#;
    let asm = AsmParser::parse(program).unwrap();
    let bytes = Translator::compile(&asm);
    assert_eq!(bytes.programsize, Programsize::Auto);
}

#[test]
fn setting_programsize_works() {
    let program = r#"#! mrasm
        *PROGRAMSIZE 1
    "#;
    let asm = AsmParser::parse(program).unwrap();
    let bytes = Translator::compile(&asm);
    assert_eq!(bytes.programsize, Programsize::Size(1));
}

/// A machine that halts on the limits only the emulator supervises.
fn strict() -> MachineConfig {
    MachineConfig {
        strict_supervision: true,
        ..MachineConfig::default()
    }
}

#[test]
fn program_counter_supervision_works_for_default_programsize() {
    run! {
        path = "../testing/programs/18-programsize-auto.asm";
        config = RunnerConfigBuilder::default()
            .with_machine_config(strict()).with_max_cycles(1_000);
        expect = RunExpectationsBuilder::default()
            .expect_state(State::ErrorStopped);
    }
}

#[test]
fn program_counter_supervision_works_for_set_programsize() {
    run! {
        path = "../testing/programs/19-programsize-set.asm";
        config = RunnerConfigBuilder::default()
            .with_machine_config(strict()).with_max_cycles(1_000);
        expect = RunExpectationsBuilder::default()
            .expect_state(State::ErrorStopped);
    }
}

#[test]
fn program_counter_halts_when_it_reaches_the_io_area() {
    // A NOP slide through all 240 bytes of RAM. Fetching the NOP at 0xEF moves
    // the PC to 0xF0, into the I/O area, which halts the hardware right away.
    // This is the hardware's own check, so it needs no strict mode. The first
    // 3 clocks are the reset: 2 stretched reset clocks and the empty word.
    run! {
        path = "../testing/programs/20-programsize-zero.asm";
        config = RunnerConfigBuilder::default().with_max_cycles(722);
        expect = RunExpectationsBuilder::default()
            .expect_state(State::Running);
    }
    run! {
        path = "../testing/programs/20-programsize-zero.asm";
        config = RunnerConfigBuilder::default().with_max_cycles(723);
        expect = RunExpectationsBuilder::default()
            .expect_state(State::ErrorStopped);
    }
}

#[test]
fn stacksize_default_limit_works() {
    run! {
        path = "../testing/programs/01-stacksize-16.asm";
        config = RunnerConfigBuilder::default()
            .with_machine_config(strict()).with_max_cycles(1_000);
        expect = RunExpectationsBuilder::default()
            .expect_state(State::ErrorStopped)
            .expect_output_ff(16);
    }
}

#[test]
fn stacksize_limit_no_set_works() {
    run! {
        path = "../testing/programs/06-stacksize-noset.asm";
        config = RunnerConfigBuilder::default()
            .with_machine_config(strict()).with_max_cycles(1_000);
        expect = RunExpectationsBuilder::default()
            .expect_state(State::ErrorStopped)
            .expect_output_ff(16);
    }
}

#[test]
fn stacksize_limit_32_works() {
    run! {
        path = "../testing/programs/02-stacksize-32.asm";
        config = RunnerConfigBuilder::default()
            .with_machine_config(strict()).with_max_cycles(1_000);
        expect = RunExpectationsBuilder::default()
            .expect_state(State::ErrorStopped)
            .expect_output_ff(32);
    }
}

#[test]
fn stacksize_limit_48_works() {
    run! {
        path = "../testing/programs/03-stacksize-48.asm";
        config = RunnerConfigBuilder::default()
            .with_machine_config(strict()).with_max_cycles(10_000);
        expect = RunExpectationsBuilder::default()
            .expect_state(State::ErrorStopped)
            .expect_output_ff(48);
    }
}

#[test]
fn stacksize_limit_64_works() {
    run! {
        path = "../testing/programs/04-stacksize-64.asm";
        config = RunnerConfigBuilder::default()
            .with_machine_config(strict()).with_max_cycles(10_000);
        expect = RunExpectationsBuilder::default()
            .expect_state(State::ErrorStopped)
            .expect_output_ff(64);
    }
}

#[test]
fn stacksize_limit_0_works() {
    // The limit is rather arbitrary here
    run! {
        path = "../testing/programs/05-stacksize-0.asm";
        config = RunnerConfigBuilder::default().with_max_cycles(10_000);
        expect = RunExpectationsBuilder::default()
            .expect_state(State::ErrorStopped)
            .expect_output_ff(229);
    }
}

#[test]
fn test_program_loading() {
    let mut machine = Machine::new(MachineConfig::default());
    let prog = &["#! mrasm", ".DB 42"].join("\n");
    let parsed = AsmParser::parse(prog).expect("Parsing failed");
    let compiled = Translator::compile(&parsed);
    machine.load(compiled);
    assert_eq!(machine.bus().memory()[0], 42);
}

#[test]
fn test_stackpointer_when_loading() {
    let mut machine = Machine::new(MachineConfig::default());
    let mut load_verify = |program: &str, ss: Stacksize| {
        let asm = AsmParser::parse(program).expect("Parsing failed");
        let bytecode = Translator::compile(&asm);
        machine.load(bytecode);
        assert_eq!(machine.stacksize(), ss)
    };
    let program_asm_default = &["#! mrasm"].join("\n");
    load_verify(program_asm_default, Stacksize::_16);

    let program_asm_0 = &["#! mrasm", "*STACKSIZE 0"].join("\n");
    load_verify(program_asm_0, Stacksize::_0);

    let program_asm_16 = &["#! mrasm", "*STACKSIZE 16"].join("\n");
    load_verify(program_asm_16, Stacksize::_16);

    let program_asm_64 = &["#! mrasm", "*STACKSIZE 64"].join("\n");
    load_verify(program_asm_64, Stacksize::_64);

    let program_asm_no_set = &["#! mrasm", "*STACKSIZE NOSET"].join("\n");
    load_verify(program_asm_no_set, Stacksize::_64);
}

#[test]
fn misr_is_set_correctly_by_key_interrupt() {
    let mut machine = Machine::new(MachineConfig::default());
    machine.raw_mut().bus_mut().write(0xF9, 0b0000_0001);
    let misr = machine.bus().read(0xF9);
    assert_eq!(misr & 0b0000_0001, 0b0000_0000);
    machine.trigger_key_interrupt();
    let misr = machine.bus().read(0xF9);
    assert_eq!(misr & 0b0000_0001, 0b0000_0001);
}

#[test]
fn define_words_equivalent_to_written_program() {
    let real = read_to_string("../testing/programs/21-simple-counter.asm").unwrap();
    let fake = read_to_string("../testing/programs/22-simple-counter-manually.asm").unwrap();
    let real_compiled = compile!(&real);
    let fake_compiled = compile!(&fake);
    assert_eq!(
        real_compiled.bytes().collect::<Vec<_>>(),
        fake_compiled.bytes().collect::<Vec<_>>()
    );
}

/// Run `machine` for at most `limit` cycles or until it stops.
fn run_until_halt(machine: &mut Machine, limit: usize) -> usize {
    let mut cycles = 0;
    for _ in 0..limit {
        machine.trigger_key_clock();
        cycles += 1;
        if machine.state() != State::Running {
            break;
        }
    }
    cycles
}

/// A program that jumps into an ISR writing `1` to FF and stopping.
///
/// `setup` is spliced in before `EI`, so a test can configure MICR, the
/// interrupt timer or the MR2DA2 as needed.
fn isr_program(setup: &str) -> String {
    format!(
        "#! mrasm\n    .ORG 0\n    JR MAIN\n    JR ISR\nMAIN:\n    LDSP 0xEF\n{}    EI\nLOOP:\n    JR LOOP\nISR:\n    MOV (0xFF), 1\n    STOP\n",
        setup
    )
}

#[test]
fn timer_edge_interrupt_fires() {
    // div3 = 50, div2 = 1, div1 = 1  =>  a period of 50 clock cycles.
    let program = isr_program(
        "    MOV (0xFC), 50\n    MOV (0xFD), 0\n    MOV (0xFD), 0x90\n    MOV (0xF9), 2\n",
    );
    let mut machine = Machine::new_with_program(MachineConfig::default(), compile!(&program));
    run_until_halt(&mut machine, 10_000);
    assert_eq!(
        machine.state(),
        State::Stopped,
        "the timer interrupt never reached the ISR"
    );
    assert_eq!(machine.bus().output_ff(), 1);
}

#[test]
fn timer_does_not_fire_when_its_micr_bit_is_clear() {
    // Same timer setup, but MICR leaves the timer interrupt disabled.
    let program = isr_program(
        "    MOV (0xFC), 50\n    MOV (0xFD), 0\n    MOV (0xFD), 0x90\n    MOV (0xF9), 0\n",
    );
    let mut machine = Machine::new_with_program(MachineConfig::default(), compile!(&program));
    run_until_halt(&mut machine, 10_000);
    assert_eq!(machine.state(), State::Running);
    assert_eq!(machine.bus().output_ff(), 0);
}

#[test]
fn minibus_edge_interrupt_from_uio1_fires() {
    // MICR bit 5 enables bus edge interrupts. Writing 0b11xxxxxx to 0xF2
    // loads the DAICR: IE | EDGE | source 001 (UIO1), rising edge.
    let program = isr_program("    MOV (0xF9), 0x20\n    MOV (0xF2), 0xF1\n");
    let mut machine = Machine::new_with_program(MachineConfig::default(), compile!(&program));
    // Let the setup run, then produce a rising edge on UIO1.
    for _ in 0..200 {
        machine.trigger_key_clock();
    }
    assert_eq!(machine.state(), State::Running, "setup should not halt");
    machine.set_universal_input_output1(true);
    run_until_halt(&mut machine, 10_000);
    assert_eq!(
        machine.state(),
        State::Stopped,
        "the UIO1 edge never reached the ISR"
    );
    assert_eq!(machine.bus().output_ff(), 1);
}

#[test]
fn minibus_level_interrupt_from_uio1_fires() {
    // MICR bit 4 enables bus level interrupts. DAICR: IE | source 001,
    // EDGE clear => level mode.
    let program = isr_program("    MOV (0xF9), 0x10\n    MOV (0xF2), 0xE1\n");
    let mut machine = Machine::new_with_program(MachineConfig::default(), compile!(&program));
    for _ in 0..200 {
        machine.trigger_key_clock();
    }
    assert_eq!(machine.state(), State::Running, "setup should not halt");
    machine.set_universal_input_output1(true);
    run_until_halt(&mut machine, 10_000);
    assert_eq!(
        machine.state(),
        State::Stopped,
        "the UIO1 level never reached the ISR"
    );
    assert_eq!(machine.bus().output_ff(), 1);
}

#[test]
fn minibus_interrupt_does_not_fire_without_its_micr_bit() {
    // DAICR is configured, but the MICR gate stays closed.
    let program = isr_program("    MOV (0xF9), 0\n    MOV (0xF2), 0xF1\n");
    let mut machine = Machine::new_with_program(MachineConfig::default(), compile!(&program));
    for _ in 0..200 {
        machine.trigger_key_clock();
    }
    machine.set_universal_input_output1(true);
    run_until_halt(&mut machine, 5_000);
    assert_eq!(machine.state(), State::Running);
    assert_eq!(machine.bus().output_ff(), 0);
}

#[test]
fn interrupt_timer_counts_every_clock_including_wait_states() {
    // A period of 100 cycles must elapse after exactly 100 clock edges,
    // regardless of what the CPU is doing meanwhile.
    let mut machine = Machine::new(MachineConfig::default());
    let bus = machine.raw_mut().bus_mut();
    bus.write(0xFC, 100); // div3 low
    bus.write(0xFD, 0); // div3 high
    bus.write(0xFD, 0x90); // enable, div1 = 1, div2 = 1
    bus.write(0xF9, 0b0000_0010); // MICR: timer edge interrupt enable
    for _ in 0..99 {
        machine.raw_mut().bus_mut().tick_timer();
    }
    assert!(
        machine.raw_mut().bus_mut().take_edge_interrupt().is_none(),
        "timer fired before its period elapsed"
    );
    machine.raw_mut().bus_mut().tick_timer();
    assert!(
        machine.raw_mut().bus_mut().take_edge_interrupt().is_some(),
        "timer did not fire after exactly 100 ticks"
    );
}

#[test]
fn interrupt_timer_divisor_three_spans_a_full_16_bits() {
    // 0xFC fills bits 7..0 and 0xFD (top bit clear) fills bits 15..8.
    // The two halves must not overlap.
    let mut machine = Machine::new(MachineConfig::default());
    let bus = machine.raw_mut().bus_mut();
    bus.write(0xFC, 0xFF);
    bus.write(0xFD, 0x01); // upper half = 1  =>  div3 = 0x01FF = 511
    bus.write(0xFD, 0x90); // enable, div1 = 1, div2 = 1
    bus.write(0xF9, 0b0000_0010); // MICR: timer edge interrupt enable
    for _ in 0..510 {
        machine.raw_mut().bus_mut().tick_timer();
    }
    assert!(machine.raw_mut().bus_mut().take_edge_interrupt().is_none());
    machine.raw_mut().bus_mut().tick_timer();
    assert!(
        machine.raw_mut().bus_mut().take_edge_interrupt().is_some(),
        "div3 did not resolve to 511; the two halves probably overlap"
    );
}

#[test]
fn byte_directive_does_not_shift_following_labels() {
    // `.BYTE 3` emits three bytes, so TARGET sits at address 5 (right after
    // the two-byte CALL and the three reserved bytes).
    let bytecode = compile!("#! mrasm\n    CALL TARGET\n    .BYTE 3\nTARGET:\n    NOP\n");
    let bytes: Vec<u8> = bytecode.bytes().copied().collect();
    assert_eq!(bytes, vec![0x28, 0x05, 0x00, 0x00, 0x00, 0x02]);
}

#[test]
fn labels_are_matched_case_insensitively() {
    // The parser compares label names case-insensitively, so the compiler
    // has to agree with it.
    let mixed = compile!("#! mrasm\nTarget:\n    JR tARGET\n");
    let plain = compile!("#! mrasm\nTARGET:\n    JR TARGET\n");
    let mixed: Vec<u8> = mixed.bytes().copied().collect();
    let plain: Vec<u8> = plain.bytes().copied().collect();
    assert_eq!(mixed, plain);
    assert_eq!(mixed, vec![0x20, 0xFE]);
}

#[test]
fn equ_constants_are_also_case_insensitive() {
    let bytecode = compile!("#! mrasm\n    .EQU Answer 42\n    LD R0, aNsWeR\n");
    let bytes: Vec<u8> = bytecode.bytes().copied().collect();
    assert_eq!(bytes, vec![0xFB, 42, 0x10]);
}

#[test]
fn fan_period_falls_as_the_fan_speeds_up() {
    let mut machine = Machine::new(MachineConfig::default());
    // A stopped fan reports the longest period.
    machine.raw_mut().bus_mut().write(0xF0, 0);
    assert_eq!(machine.bus().read(0xF2), 255);
    // Full scale (2.55 V) reports the shortest.
    machine.raw_mut().bus_mut().write(0xF0, 255);
    assert_eq!(machine.bus().read(0xF2), 0);
    // And it decreases monotonically in between.
    let mut last = 256u16;
    for value in [0u8, 51, 128, 200, 255] {
        machine.raw_mut().bus_mut().write(0xF0, value);
        let period = machine.bus().read(0xF2) as u16;
        assert!(
            period < last,
            "period did not decrease at ORG1 = {}: {} !< {}",
            value,
            period,
            last
        );
        last = period;
    }
}

/// Drive UIO1 as a square wave and return the value of the output register FF.
///
/// `half` is the number of clock cycles each phase is held for. The machine is
/// given `warmup` cycles first so that the program's setup can finish.
fn count_square_wave(program: &str, edges: usize, half: usize, warmup: usize) -> u8 {
    let mut machine = Machine::new_with_program(MachineConfig::default(), compile!(program));
    for _ in 0..warmup {
        machine.trigger_key_clock();
    }
    assert_eq!(
        machine.state(),
        State::Running,
        "the program halted during setup"
    );
    // Held high first, so each iteration is a rising edge followed by a falling
    // one — the same shape the loop that used to live here produced by hand.
    let wave = SquareWave::new(half).starting_high().starting_at(warmup);
    for cycle in warmup..(warmup + 2 * half * edges) {
        wave.drive(&mut machine, UioPin::Uio1, cycle);
        machine.trigger_key_clock();
    }
    machine.bus().output_ff()
}

/// Counts rising edges on UIO1 with a minibus edge interrupt.
const EDGE_COUNTER: &str = "#! mrasm
    .ORG 0
    JR MAIN
    .ORG 2
    MOV (0xF3), 0            ; acknowledge: clear the board's interrupt FF
    INC R0
    ST (0xFF), R0
    RETI
MAIN:
    LDSP 0xEF
    MOV (0xF2), 0b10000000   ; UDR: UIO1..UIO3 are inputs
    MOV (0xF2), 0b11110001   ; DAICR: on, edge, rising, source UIO1
    MOV (0xF9), 0b00100000   ; MICR: let the minibus interrupt in
    MOV (0xF3), 0            ; drop any stale edge
    EI
LOOP:
    JR LOOP
";

/// Counts the same edges by polling the board status register instead.
const POLLING_COUNTER: &str = "#! mrasm
    .ORG 0
    MOV (0xF2), 0b10000000   ; UDR: UIO1..UIO3 are inputs
    CLR R0                   ; event counter
    CLR R2                   ; level seen on the previous pass
WAIT:
    LD R1, (0xF1)            ; board status register
    BITC R1, 0xFE            ; keep bit 0 only, which is UIO1
    CMP R1, R2
    JZS WAIT                 ; level unchanged
    MOV R2, R1               ; remember the new level
    TST R1
    JZS WAIT                 ; it fell to zero, so not a rising edge
    INC R0
    ST (0xFF), R0
    JR WAIT
";

#[test]
fn minibus_interrupt_counts_every_edge_of_a_square_wave() {
    assert_eq!(count_square_wave(EDGE_COUNTER, 20, 200, 400), 20);
    assert_eq!(count_square_wave(EDGE_COUNTER, 40, 100, 400), 40);
}

#[test]
fn polling_counts_every_edge_of_a_square_wave() {
    assert_eq!(count_square_wave(POLLING_COUNTER, 20, 200, 400), 20);
}

#[test]
fn edge_counters_ignore_a_line_that_never_rises() {
    // UIO1 is never driven, so neither counter may report an event.
    for program in [EDGE_COUNTER, POLLING_COUNTER] {
        let mut machine = Machine::new_with_program(MachineConfig::default(), compile!(program));
        for _ in 0..5_000 {
            machine.trigger_key_clock();
        }
        assert_eq!(machine.bus().output_ff(), 0);
    }
}

#[test]
fn an_interrupt_driven_counter_outruns_a_polling_one() {
    // Both count 20 edges when the wave is slow.
    assert_eq!(count_square_wave(EDGE_COUNTER, 20, 200, 400), 20);
    assert_eq!(count_square_wave(POLLING_COUNTER, 20, 200, 400), 20);
    // At 30 cycles per phase the ISR still keeps up and the poll loop does not.
    assert_eq!(count_square_wave(EDGE_COUNTER, 20, 30, 400), 20);
    assert!(
        count_square_wave(POLLING_COUNTER, 20, 30, 400) < 20,
        "the polling loop was expected to miss edges at this rate"
    );
}

#[test]
fn timer_interrupt_counts_at_the_configured_rate() {
    // div3 = 100, div2 = 1, div1 = 1  =>  one interrupt every 100 cycles.
    let program = "#! mrasm
    .ORG 0
    JR MAIN
    .ORG 2
    INC R0
    ST (0xFF), R0
    RETI
MAIN:
    LDSP 0xEF
    MOV (0xFC), 100          ; divider 3, low byte
    MOV (0xFD), 0            ; divider 3, upper bits
    MOV (0xFD), 0b10010000   ; on, divider 2 = 1, divider 1 = 1
    MOV (0xF9), 0b00000010   ; MICR: interrupt on timer
    EI
LOOP:
    JR LOOP
";
    let mut machine = Machine::new_with_program(MachineConfig::default(), compile!(program));
    for _ in 0..10_000 {
        machine.trigger_key_clock();
    }
    // 10000 cycles at a period of 100 is 100 interrupts, less the handful of
    // cycles the setup needs before `EI`.
    let counted = machine.bus().output_ff();
    assert!(
        (98..=100).contains(&counted),
        "expected roughly 100 timer interrupts, counted {}",
        counted
    );
}

// ---------------------------------------------------------------------------
// Behaviour of the hardware (MR2a v1.3.6.1 schematics), see
// docs/minirechner/findings/cycle-accuracy*.md. The clock numbers were taken
// from a clock-level model of the schematics, run in lockstep with this
// emulator (docs/minirechner/work/cycle/lockstep.py).
// ---------------------------------------------------------------------------

/// A machine with `image` in RAM, right after the reset, with key edge
/// interrupts enabled in the MICR.
fn machine_with(image: &[(u8, &str)]) -> Machine {
    let mut machine = Machine::new(MachineConfig::default());
    machine.master_reset();
    for (start, hex) in image {
        let hex: String = hex.chars().filter(|c| !c.is_whitespace()).collect();
        for (i, at) in (0..hex.len()).step_by(2).enumerate() {
            let byte = u8::from_str_radix(&hex[at..at + 2], 16).unwrap();
            machine.raw_mut().bus_mut().memory_mut()[*start as usize + i] = byte;
        }
    }
    machine.raw_mut().bus_mut().write(0xF9, 0x01);
    machine
}

/// Clock until the machine halts, failing after `limit` clocks.
fn clock_until_halt(machine: &mut Machine, limit: usize) {
    for _ in 0..limit {
        if machine.state() != State::Running {
            return;
        }
        machine.raw_mut().trigger_clock_edge();
    }
    panic!("the machine did not halt within {limit} clocks");
}

/// The clocks the reset takes before word 0.0 runs.
const RESET_CLOCKS: usize = 3;

#[test]
fn mul_keeps_an_overflow_in_the_carry() {
    // MOV R0,3 ; MOV R1,0x80 ; MUL R0,R1 ; STOP
    let mut machine = machine_with(&[(0, "FB0310 FB8011 B4 01")]);
    clock_until_halt(&mut machine, 200);
    assert_eq!(machine.registers()[RegisterNumber::R0], 0x80);
    assert!(machine.registers().carry_flag(), "3 * 0x80 overflows");
}

#[test]
fn the_flag_register_bits_7_to_4_read_zero() {
    // LDSP 0xE0 ; EI ; PUSH F ; POP R0 ; DI ; STOP
    let mut machine = machine_with(&[(0, "FBE040 08 18 14 0C 01")]);
    clock_until_halt(&mut machine, 200);
    assert_eq!(machine.registers()[RegisterNumber::R0], 0x0C);
}

#[test]
fn ldfr_takes_only_ie_from_its_operand() {
    // C, Z and N come from the ALU, which passes the operand through.
    for (operand, flags) in [
        (0x00, 0x02),
        (0x01, 0x00),
        (0x05, 0x00),
        (0x84, 0x04),
        (0x08, 0x08),
    ] {
        // LDSP 0xE0 ; LDFR operand ; STOP
        let program = format!("FBE040 FB{operand:02X}44 01");
        let mut machine = machine_with(&[(0, program.as_str())]);
        clock_until_halt(&mut machine, 200);
        assert_eq!(
            machine.registers()[RegisterNumber::R4],
            flags,
            "LDFR 0x{operand:02X}"
        );
    }
}

#[test]
fn stope_and_stop_leave_the_pc_on_the_stop_byte_and_continue() {
    // NOP ; STOPE ; NOP ; STOP
    let mut machine = machine_with(&[(0, "02 00 02 01")]);
    clock_until_halt(&mut machine, 100);
    assert_eq!(machine.state(), State::ErrorStopped);
    assert_eq!(machine.registers()[RegisterNumber::R3], 0x01);
    machine.trigger_key_continue();
    assert_eq!(machine.state(), State::Running);
    clock_until_halt(&mut machine, 100);
    assert_eq!(machine.state(), State::Stopped);
    assert_eq!(machine.registers()[RegisterNumber::R3], 0x03);
}

#[test]
fn an_error_stop_cannot_be_continued() {
    // LDSP 0xF0: the SP points into the I/O area.
    let mut machine = machine_with(&[(0, "FBF040 02")]);
    clock_until_halt(&mut machine, 100);
    assert_eq!(machine.state(), State::ErrorStopped);
    machine.trigger_key_continue();
    for _ in 0..20 {
        machine.raw_mut().trigger_clock_edge();
    }
    assert_eq!(machine.state(), State::ErrorStopped);
}

#[test]
fn every_bus_access_takes_two_clocks() {
    // LOOP: ST (0xFF),R0 ; COM R0 ; JR LOOP
    // ST (0xFF),R0 = 10 clocks (3 bus accesses), COM = 3, JR taken = 5.
    let mut machine = machine_with(&[(0, "F01FFF 30 20FA")]);
    let mut changes = vec![];
    let mut last = machine.bus().output_ff();
    for clock in 0..200 {
        machine.raw_mut().trigger_clock_edge();
        if machine.bus().output_ff() != last {
            last = machine.bus().output_ff();
            changes.push(clock);
        }
    }
    let periods: Vec<_> = changes.windows(2).map(|w| w[1] - w[0]).collect();
    assert!(periods.len() > 3);
    assert!(periods.iter().all(|p| *p == 18), "{periods:?}");
}

#[test]
fn a_reset_takes_three_clocks_before_word_0_0() {
    let mut machine = machine_with(&[(0, "02")]);
    for _ in 0..RESET_CLOCKS {
        assert_ne!(*machine.microprogram_word(), MicroprogramRam::CONTENT[0]);
        machine.raw_mut().trigger_clock_edge();
    }
    assert_eq!(*machine.microprogram_word(), MicroprogramRam::CONTENT[0]);
}

/// Count the interrupt entries (microword 0.16) in `clocks` clocks, with key
/// edges before the given clocks (counted from word 0.0).
fn interrupt_entries(image: &[(u8, &str)], clocks: usize, edges: &[usize]) -> usize {
    let mut machine = machine_with(image);
    let mut entries = 0;
    for clock in 1..=RESET_CLOCKS + clocks {
        if clock > RESET_CLOCKS && edges.contains(&(clock - RESET_CLOCKS)) {
            machine.trigger_key_interrupt();
        }
        let before = machine.microprogram_address();
        machine.raw_mut().trigger_clock_edge();
        if machine.microprogram_address() == 16 && before != 16 {
            entries += 1;
        }
    }
    entries
}

#[test]
fn ldfr_checks_for_an_interrupt_with_the_old_ie() {
    // 00 JR 0x10 ; 02 ISR: INC R2 ; RETI ; 10 LDSP 0xE0 ; LDFR 0x08 ; NOP ; STOP
    let image = [
        (0x00, "200E"),
        (0x02, "462C"),
        (0x10, "FBE040 FB0844 02 01"),
    ];
    // An edge during LDFR is tested with IE still 0, and thrown away.
    assert_eq!(interrupt_entries(&image, 70, &[18]), 0);
    // An edge after LDFR's interrupt test is taken after the NOP.
    assert_eq!(interrupt_entries(&image, 70, &[24]), 1);
}

#[test]
fn an_edge_in_the_clock_after_an_accepted_interrupt_is_lost() {
    // 00 JR 0x10 ; 02 ISR: RETI ; 10 LDSP 0xE0 ; EI ; LOOP: NOP ; JR LOOP
    let image = [(0x00, "200E"), (0x02, "2C"), (0x10, "FBE040 08 02 20FD")];
    assert_eq!(interrupt_entries(&image, 110, &[30, 35]), 1);
    assert_eq!(interrupt_entries(&image, 110, &[30, 36]), 2);
}

#[test]
fn reti_is_decoded_from_0x2c_to_0x2f() {
    for opcode in 0x2C..=0x2F_u8 {
        // 00 JR 0x10 ; 02 ISR: INC R2 ; RETI ; 10 LDSP 0xE0 ; EI ; LOOP: JR LOOP
        let isr = format!("46{opcode:02X}");
        let mut machine = machine_with(&[(0x00, "200E"), (0x02, &isr), (0x10, "FBE040 08 20FE")]);
        for _ in 0..40 {
            machine.raw_mut().trigger_clock_edge();
        }
        machine.trigger_key_interrupt();
        assert!(MISR::from_bits_truncate(machine.bus().read(0xF9))
            .contains(MISR::KEY_INTERRUPT_PENDING));
        for _ in 0..60 {
            machine.raw_mut().trigger_clock_edge();
        }
        assert_eq!(
            machine.registers()[RegisterNumber::R2],
            1,
            "opcode 0x{opcode:02X}"
        );
        assert!(
            !MISR::from_bits_truncate(machine.bus().read(0xF9))
                .contains(MISR::KEY_INTERRUPT_PENDING),
            "opcode 0x{opcode:02X} should clear the MISR"
        );
    }
}

#[test]
fn loading_a_program_keeps_the_inputs_and_master_reset_resets_the_board() {
    let mut machine = Machine::new(MachineConfig::default());
    machine.set_input_fc(0x42);
    machine.raw_mut().bus_mut().write(0xF0, 0x55);
    machine.load(compile!("#! mrasm\n    STOP\n"));
    assert_eq!(
        machine.bus().read(0xFC),
        0x42,
        "an upload is only a CPU reset"
    );
    machine.master_reset();
    assert_eq!(machine.bus().read(0xFC), 0x00);
    assert_eq!(*machine.bus().board().digital_output1(), 0x00);
}

/// The timer set to 1000 ticks of its 7.3728 MHz clock (T1 = 1, T2 = 1000,
/// T3 = 0), which is 500 clocks at the default CPU clock, followed by `body`.
fn timer_program(body: &str) -> String {
    format!("#! mrasm\n    MOV (0xFC), 0\n    MOV (0xFD), 0\n    MOV (0xFD), 0x9C\n{body}")
}

fn timer_warnings(machine: &Machine) -> usize {
    machine
        .supervision_warnings()
        .iter()
        .filter(|w| matches!(w, SupervisionWarning::TimerRestartedBeforeInterrupt { .. }))
        .count()
}

#[test]
fn rewriting_the_timer_faster_than_its_period_is_reported() {
    // Like 5a.2a: the main loop rewrites the timer on every pass.
    let program = timer_program("LOOP:\n    MOV (0xFC), 0\n    JR LOOP\n");
    let mut machine = Machine::new(MachineConfig::default());
    machine.load(compile!(&program));
    for _ in 0..2_000 {
        machine.raw_mut().trigger_clock_edge();
    }
    assert_eq!(
        timer_warnings(&machine),
        1,
        "{:?}",
        machine.supervision_warnings()
    );
    assert_eq!(
        machine.state(),
        State::Running,
        "only a warning without strict mode"
    );
    match machine.supervision_warnings()[0] {
        SupervisionWarning::TimerRestartedBeforeInterrupt { interval, period } => {
            assert_eq!(period, 500);
            assert!(interval < 30, "the loop is short: {interval}");
        }
        ref other => panic!("unexpected warning {other:?}"),
    }
}

#[test]
fn rewriting_the_timer_faster_than_its_period_halts_in_strict_mode() {
    let program = timer_program("LOOP:\n    MOV (0xFC), 0\n    JR LOOP\n");
    let mut machine = Machine::new(strict());
    machine.load(compile!(&program));
    for _ in 0..2_000 {
        machine.raw_mut().trigger_clock_edge();
    }
    assert_eq!(timer_warnings(&machine), 1);
    assert_eq!(machine.state(), State::ErrorStopped);
}

#[test]
fn setting_the_timer_up_once_is_not_reported() {
    let program = timer_program("LOOP:\n    INC R0\n    JR LOOP\n");
    let mut machine = Machine::new(strict());
    machine.load(compile!(&program));
    for _ in 0..5_000 {
        machine.raw_mut().trigger_clock_edge();
    }
    assert_eq!(timer_warnings(&machine), 0);
    assert_eq!(machine.state(), State::Running);
}

#[test]
fn rewriting_the_timer_slower_than_its_period_is_not_reported() {
    // About 100 * 9 clocks between two writes, more than the 500 of a period.
    let program = timer_program(
        "LOOP:\n    MOV R0, 100\nDELAY:\n    DEC R0\n    JZC DELAY\n    MOV (0xFC), 0\n    JR LOOP\n",
    );
    let mut machine = Machine::new(strict());
    machine.load(compile!(&program));
    for _ in 0..20_000 {
        machine.raw_mut().trigger_clock_edge();
    }
    assert_eq!(timer_warnings(&machine), 0);
    assert_eq!(machine.state(), State::Running);
}

#[test]
fn the_timer_check_follows_the_clock_frequency() {
    // At a 64 times slower CPU clock, the same short loop is far slower than
    // the timer, whose clock is fixed.
    let program = timer_program("LOOP:\n    MOV (0xFC), 0\n    JR LOOP\n");
    let mut machine = Machine::new(strict());
    machine.load(compile!(&program));
    machine
        .raw_mut()
        .set_clock_frequency(DEFAULT_CLOCK_FREQUENCY / 64.0);
    for _ in 0..2_000 {
        machine.raw_mut().trigger_clock_edge();
    }
    assert_eq!(timer_warnings(&machine), 0);
}
