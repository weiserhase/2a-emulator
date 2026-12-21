// The binary literals are grouped by the fields of the microword.
#![allow(clippy::unusual_byte_groupings)]

use super::*;

fn w(bits: u32) -> Mr2iWord {
    Mr2iWord::new(bits).unwrap()
}

/// A machine with `words` at address 0 and up, run up to word 0.
fn machine(words: &[u32]) -> Mr2iMachine {
    let mut all = Mr2iProgram::looping().words().to_owned();
    for (address, bits) in words.iter().enumerate() {
        all[address] = w(*bits);
    }
    let mut machine = Mr2iMachine::new();
    machine.load(Mr2iProgram::from_words(all));
    while machine.current_word().is_none() {
        machine.trigger_clock_edge();
    }
    machine
}

/// Execute one microinstruction, returning the clocks it took.
fn step(machine: &mut Mr2iMachine) -> usize {
    let mut clocks = 0;
    let mut last = false;
    while !machine.is_instruction_step_over(last) {
        last = machine.is_instruction_done();
        machine.trigger_clock_edge();
        clocks += 1;
    }
    clocks
}

fn address(machine: &Mr2iMachine) -> usize {
    machine.current_word().unwrap().0
}

#[test]
fn the_first_word_is_current_three_clocks_after_a_reset() {
    let mut machine = Mr2iMachine::new();
    for _ in 0..2 {
        assert!(machine.is_in_reset());
        machine.trigger_clock_edge();
        assert_eq!(machine.current_word(), None);
    }
    // The empty word runs once and jumps to word 0.
    assert!(!machine.is_in_reset());
    machine.trigger_clock_edge();
    assert_eq!(machine.current_word(), Some((0, Mr2iWord::looping(0))));
}

#[test]
fn an_assembly_step_after_a_reset_ends_at_word_0() {
    let mut machine = Mr2iMachine::new();
    machine.set_step_mode(StepMode::Assembly);
    machine.trigger_key_clock();
    assert_eq!(machine.current_word(), Some((0, Mr2iWord::looping(0))));
    assert_eq!(machine.registers(), &[0; 8]);
}

#[test]
fn a_word_without_bus_access_takes_one_clock() {
    // R0 = 5; R1 = R0 + 1
    let mut machine = machine(&[
        0b00_00001_00_000_0101_01_01_1100_0,
        0b00_00010_00_000_0001_11_01_0100_0,
    ]);
    assert_eq!(step(&mut machine), 1);
    assert_eq!(machine.registers()[0], 5);
    assert_eq!(address(&machine), 1);
    assert_eq!(step(&mut machine), 1);
    assert_eq!(machine.registers()[1], 6);
}

#[test]
fn a_bus_access_takes_two_clocks_and_writes_in_the_second() {
    // R1 = FE; (R1),R7 = 7
    let mut machine = machine(&[
        0b00_00001_00_001_1110_01_01_1100_0,
        0b00_00010_11_001_0111_11_01_1100_0,
    ]);
    step(&mut machine);
    // The edge that loaded the word started the wait clock, and its falling
    // edge raised the write strobe.
    assert_eq!(address(&machine), 1);
    assert!(machine.write_strobe);
    assert_eq!(machine.bus().output_fe(), 0);
    // The strobe ends at the falling edge of the second clock: the device
    // takes the data. The register still waits for the next rising edge.
    machine.trigger_clock_edge();
    assert_eq!(address(&machine), 1);
    assert_eq!(machine.bus().output_fe(), 7);
    assert_eq!(machine.registers()[7], 0);
    machine.trigger_clock_edge();
    assert_eq!(address(&machine), 2);
    assert_eq!(machine.registers()[7], 7);
}

#[test]
fn reads_come_from_the_shared_bus() {
    // R0 = FD; R1 = (R0)
    let mut machine = machine(&[
        0b00_00001_00_000_1101_01_01_1100_0,
        0b00_00010_01_000_0001_11_10_0001_0,
    ]);
    machine.bus_mut().input_fd(0x5A);
    step(&mut machine);
    assert_eq!(step(&mut machine), 2);
    assert_eq!(machine.registers()[1], 0x5A);
}

/// The flag register loads while the CPU waits, so the second clock of a bus
/// access computes with the new carry (MR2i `data`: the flags' CE is MCHFLG,
/// not gated by WAITST).
#[test]
fn a_bus_access_with_mchflg_loads_the_flags_twice() {
    // R0 = 0 (address); R2 = 1; R2 = (R0) + R2 + C; CHFL
    let mut machine = machine(&[
        0b00_00001_00_000_0000_01_01_0011_0,
        0b00_00010_00_010_0001_01_01_1100_0,
        0b00_00011_01_000_0010_11_10_0110_1,
    ]);
    machine.bus_mut().memory_mut()[0] = 0xFF;
    step(&mut machine);
    step(&mut machine);
    assert_eq!(machine.registers()[2], 1);
    assert!(!machine.flags().carry);
    // End of the wait clock: 0xFF + 1 + 0 = 0x00, carry. Only the flags load.
    machine.trigger_clock_edge();
    assert!(machine.flags().carry);
    assert_eq!(machine.registers()[2], 1);
    // End of the second clock: 0xFF + 1 + 1 = 0x01, carry. An emulator that
    // executes whole words would write 0x00 here.
    machine.trigger_clock_edge();
    assert_eq!(machine.registers()[2], 0x01);
    assert!(machine.flags().carry);
}

/// From the original 2i emulator.
#[test]
fn multiplication() {
    let program = [
        0b00_00001_00_000_1100_01_01_1100_0, // in:  R0 = FC
        0b00_00010_01_000_0000_01_10_0001_0, //      R0 = (R0)
        0b00_00011_00_001_1101_01_01_1100_0, //      R1 = FD
        0b00_00100_01_001_0000_01_10_0001_0, //      R1 = (R1)
        0b00_00101_00_010_0000_01_00_0011_0, //      R2 = 0
        0b10_00111_00_000_0000_00_00_0001_0, // tst: TEST R0, ZO
        0b00_01000_00_000_1111_01_01_0100_0, //      R0 = R0 + FF, JP add
        0b00_01001_00_001_1110_01_01_1100_0, //      R1 = FF, JP out
        0b00_00101_00_010_0001_01_00_0100_0, // add: R2 = R2 + R1, JP tst
        0b00_00000_11_001_0010_00_00_1100_0, // out: (R1) = R2, JP in
    ];
    let mult = |a, b| {
        let mut machine = machine(&program);
        machine.bus_mut().input_fc(a);
        machine.bus_mut().input_fd(b);
        // Until the first result is written
        while address(&machine) != 0b01001 {
            step(&mut machine);
        }
        step(&mut machine);
        machine.bus().output_fe()
    };
    assert_eq!(mult(0, 0), 0);
    assert_eq!(mult(1, 0), 0);
    assert_eq!(mult(0, 1), 0);
    assert_eq!(mult(1, 1), 1);
    assert_eq!(mult(3, 7), 21);
    assert_eq!(mult(7, 3), 21);
    assert_eq!(mult(22, 11), 242);
    assert_eq!(mult(22, 12), 8);
    assert_eq!(mult(128, 64), 0);
    assert_eq!(mult(142, 142), 196);
}

/// From the original 2i emulator: which signal replaces NA0.
#[test]
fn next_address() {
    // (MAC NA, ALU output flags C N Z, stored carry, CONT, INT sources)
    let na = |mac_na: u32, co, no, zo, cf, cont, ifq| {
        let mut machine = machine(&[]);
        machine.word = w(mac_na << 18);
        machine.flags.carry = cf;
        machine.cont = cont;
        machine.ifq = ifq;
        // Feed the ALU output flags through B: SETC / B with a constant
        let mut bits = mac_na << 18 | 1 << 5;
        bits |= if co { 0b1101 } else { 0b1100 } << 1;
        let constant = match (no, zo) {
            (true, _) => 0b1000,
            (false, true) => 0b0000,
            (false, false) => 0b0001,
        };
        bits |= constant << 9;
        machine.word = w(bits);
        machine.settle();
        machine.next_address()
    };
    let f = false;
    let t = true;
    // No modification
    assert_eq!(na(0b00_00000, f, f, f, f, f, f), 0b00000);
    assert_eq!(na(0b00_11100, f, f, f, f, f, f), 0b11100);
    assert_eq!(na(0b00_11111, t, t, f, t, t, t), 0b11111);
    // CONT
    assert_eq!(na(0b01_11110, f, f, f, f, f, f), 0b11110);
    assert_eq!(na(0b01_11110, f, f, f, f, t, f), 0b11111);
    // Stored carry
    assert_eq!(na(0b01_11111, t, f, f, f, f, f), 0b11110);
    assert_eq!(na(0b01_11111, f, f, f, t, f, f), 0b11111);
    // Carry out
    assert_eq!(na(0b10_11110, f, f, f, t, f, f), 0b11110);
    assert_eq!(na(0b10_11110, t, f, f, f, f, f), 0b11111);
    // Zero out
    assert_eq!(na(0b10_11111, f, f, f, f, f, f), 0b11110);
    assert_eq!(na(0b10_11111, f, f, t, f, f, f), 0b11111);
    // Negative out
    assert_eq!(na(0b11_11110, f, f, f, f, f, f), 0b11110);
    assert_eq!(na(0b11_11110, f, t, f, f, f, f), 0b11111);
    // INT
    assert_eq!(na(0b11_11111, f, f, f, f, t, f), 0b11110);
    assert_eq!(na(0b11_11111, f, f, f, f, f, t), 0b11111);
}

/// From the original 2i emulator: a condition on CF sees the flag register
/// before the word updates it.
#[test]
fn a_carry_test_sees_the_flags_before_the_update() {
    // TEST R0 + FF + 1 (ADDS); CF 0011C; CHFL
    let word = 0b01_00111_00_000_1111_00_0_1_0101_1;
    let mut machine = machine(&[word]);
    machine.flags.carry = false;
    step(&mut machine);
    assert_eq!(address(&machine), 0b00110);
    // 0 - 0 (as 0 + FF + 1): no borrow
    assert!(!machine.flags().carry);

    let mut machine = machine_at(word, true);
    step(&mut machine);
    assert_eq!(address(&machine), 0b00111);
}

fn machine_at(bits: u32, carry: bool) -> Mr2iMachine {
    let mut machine = machine(&[bits]);
    machine.flags.carry = carry;
    machine.settle();
    machine
}

/// A program that waits at 0 for `CONT` (MAC 010) and at 2 for `INT`
/// (MAC 111).
fn wait_program() -> Mr2iMachine {
    machine(&[
        0b01_00000_00_000_0000_00_00_0000_0, // 0: NOP; INTA 0000I
        0b00_00010_00_000_0000_00_00_0000_0, // 1: NOP; JMP 00010
        0b11_00011_00_000_0000_00_00_0000_0, // 2: NOP; INTB 0001I
        0b00_00011_00_000_0000_00_00_0000_0, // 3: LOOP
    ])
}

#[test]
fn the_interrupt_key_is_seen_by_one_word_and_sets_ifq() {
    let mut machine = wait_program();
    step(&mut machine);
    step(&mut machine);
    assert_eq!(address(&machine), 0);
    machine.trigger_key_interrupt();
    assert!(machine.cont());
    assert!(machine.ifq());
    step(&mut machine);
    assert_eq!(address(&machine), 1);
    assert!(!machine.cont());
    // IFQ was set by the same key, and is cleared by the test that finds it.
    step(&mut machine);
    step(&mut machine);
    assert_eq!(address(&machine), 3);
    assert!(!machine.ifq());
}

#[test]
fn the_continue_key_is_int_for_one_word_without_ifq() {
    let mut machine = wait_program();
    machine.ifq = false;
    machine.word = machine.program.words()[2];
    machine.address = 2;
    machine.settle();
    step(&mut machine);
    assert_eq!(address(&machine), 2);
    machine.trigger_key_continue();
    assert!(!machine.ifq());
    assert!(machine.int());
    step(&mut machine);
    assert_eq!(address(&machine), 3);
}

#[test]
fn ifq_waits_for_the_test() {
    let mut machine = wait_program();
    machine.trigger_key_interrupt();
    // Word 0 sees CONT and goes on; IFQ stays until word 2 tests it.
    for _ in 0..2 {
        step(&mut machine);
    }
    assert!(machine.ifq());
    step(&mut machine);
    assert_eq!(address(&machine), 3);
    assert!(!machine.ifq());
}

#[test]
fn the_timer_raises_cont() {
    let mut machine = wait_program();
    // Timer on, shortest period
    machine.bus_mut().write(0xFC, 1);
    machine.bus_mut().write(0xFD, 0b1001_0000);
    let mut steps = 0;
    while address(&machine) == 0 && steps < 100_000 {
        step(&mut machine);
        steps += 1;
    }
    assert_eq!(address(&machine), 1, "the timer never ran out");
}

#[test]
fn a_reset_clears_ifq_and_the_registers() {
    let mut machine = machine(&[0b00_00000_00_011_0101_01_01_1100_1]);
    step(&mut machine);
    machine.trigger_key_interrupt();
    assert!(machine.ifq());
    machine.cpu_reset();
    assert!(!machine.ifq());
    assert_eq!(machine.registers(), &[0; 8]);
    assert_eq!(machine.flags(), Mr2iFlags::default());
    assert_eq!(machine.current_word(), None);
}

#[test]
fn loading_keeps_the_memory_and_inputs() {
    let mut machine = Mr2iMachine::new();
    machine.bus_mut().memory_mut()[3] = 42;
    machine.bus_mut().input_fc(7);
    machine.load(Mr2iProgram::looping());
    assert_eq!(machine.bus().memory()[3], 42);
    assert_eq!(machine.bus().read(0xFC), 7);
}

#[test]
fn reading_the_idle_bus_warns() {
    // R0 = (R0) without BUSEN
    let mut machine = machine(&[0b00_00001_00_000_0000_01_10_0001_0]);
    step(&mut machine);
    assert_eq!(
        machine.supervision_warnings(),
        &[SupervisionWarning::AluReadsIdleBus { address: 0 }]
    );
    assert_eq!(machine.state(), State::Running);
}

#[test]
fn reading_the_idle_bus_halts_in_strict_mode() {
    let mut machine = machine(&[0b00_00001_00_000_0000_01_10_0001_0]);
    machine.set_strict_supervision(true);
    step(&mut machine);
    assert_eq!(machine.state(), State::ErrorStopped);
}

#[test]
fn passing_b_does_not_read_the_bus() {
    // MALUIA set, but the ALU passes B: no warning
    let mut machine = machine(&[0b00_00001_00_000_0011_01_11_1100_0]);
    step(&mut machine);
    assert!(machine.supervision_warnings().is_empty());
    assert_eq!(machine.registers()[0], 3);
}

#[test]
fn a_program_that_reads_its_inputs_once_needs_a_reset_after_changing_them() {
    // Like the course's 2a-b.2i: R7 = FC; R5 = FE; R0 = (R7); (R5) = R0,
    // then loop there
    let mut machine = machine(&[
        0b00_00001_00_111_1100_01_01_1100_0,
        0b00_00010_00_101_1110_01_01_1100_0,
        0b00_00011_01_111_0000_11_10_0001_0,
        0b00_00011_11_101_0000_00_00_1100_0,
    ]);
    machine.bus_mut().input_fc(5);
    for _ in 0..20 {
        machine.trigger_clock_edge();
    }
    assert_eq!(machine.bus().output_fe(), 5);
    // The program is past the read: a new input changes nothing ...
    machine.bus_mut().input_fc(9);
    for _ in 0..20 {
        machine.trigger_clock_edge();
    }
    assert_eq!(machine.bus().output_fe(), 5);
    // ... until a reset runs it again, as on the board.
    machine.cpu_reset();
    for _ in 0..20 {
        machine.trigger_clock_edge();
    }
    assert_eq!(machine.bus().output_fe(), 9);
}

#[test]
fn a_loop_that_copies_fc_to_fe_follows_the_input() {
    // The course's input-output.2i
    let program: Mr2iProgram = "\
        00000: 00 00001   0 0   111 1100 0 1   0 1 1100   0
        00001: 00 00010   0 0   110 1110 0 1   0 1 1100   0
        00010: 00 00011   0 1   111 0000 1 1   1 0 0001   0
        00011: 00 00010   1 1   110 0000 0 0   0 0 1100   0
    "
    .parse()
    .unwrap();
    let mut machine = Mr2iMachine::new();
    machine.load(program);
    for input in [0x2A, 0x00, 0xFF, 0x81] {
        machine.bus_mut().input_fc(input);
        for _ in 0..8 {
            machine.trigger_clock_edge();
        }
        assert_eq!(machine.bus().output_fe(), input);
    }
}
