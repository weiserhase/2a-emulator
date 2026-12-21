//! The Minirechner 2i: a pure microprogram machine on the board of the 2a.
//!
//! The 2i and the 2a are the same board with a different FPGA design (`0201`
//! instead of `0202`). Memory, input and output registers, UART, interrupt
//! timer and the MR2DA2 extension board are the same, so the 2i uses the
//! same [`Bus`]. Only the CPU differs: the 2i runs a microprogram of 32 words
//! of 25 bits, written by the user, and has no opcode register.
//!
//! Like the 2a's [`RawMachine`](super::RawMachine), the CPU is emulated clock
//! by clock, following the MR2i v1.3.6.1 schematics (sheets `cpu`, `control`,
//! `data`, `reg8x8` and the shared `cpubusctr` and `mpram`):
//!
//! - **Microprogram register:** the synchronous microprogram RAM holds the
//!   current word (`MPD`). It loads the next word at a rising edge unless the
//!   CPU waits for the bus (`WAITST`), and holds the empty word during a
//!   reset.
//! - **Next address:** `NA4..1` and, as bit 0, the signal `{MAC1, MAC0, NA0}`
//!   selects: `0`, `1`, `CONT`, `CF`, `CO`, `ZO`, `NO`, `INT`.
//! - **Bus:** every access takes two clocks, the CPU waits in the first. A
//!   write takes effect at the falling edge that ends the write strobe, in
//!   the second clock. There is no data register: the ALU sees the bus data
//!   directly.
//! - **Registers:** `R0` to `R7` are plain registers. The ALU result is
//!   written at the rising edge, but not while the CPU waits.
//! - **Flags:** `CF`, `ZF` and `NF` are a separate register. It loads when
//!   `MCHFLG` is set, *also* while the CPU waits: a bus access with `MCHFLG`
//!   loads the flags twice, and the second clock already computes with the
//!   new carry.
//! - **Interrupts:** there is no interrupt controller. `CONT` is the
//!   interrupt key or the timer output, a level. Its rising edge sets the
//!   flip-flop `IFQ`. `INT` is `CLOOP` (the CONTINUE key) or `INTL` (the
//!   interrupt line of the bus) or `IFQ`. Testing `INT` while `IFQ` is set
//!   clears `IFQ`.
//!
//! The emulator presses a key for exactly one microinstruction, the next one
//! executed. In the 2i manual's terms: the interrupt key is `continue`, the
//! CONTINUE key is `loop`.
use log::{trace, warn};

use std::mem;

mod program;
mod word;

pub use program::{Mr2iParseError, Mr2iParseErrorKind, Mr2iProgram, WORDS};
pub use word::{Mr2iWord, WordTooLarge};

use super::{AluInput, AluOutput, Bus, State, StepMode, SupervisionWarning};

/// The flag register of the Minirechner 2i (an `fd4ce` in `data`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Mr2iFlags {
    /// `CF`, the carry flag. It is also the carry input of the ALU.
    pub carry: bool,
    /// `ZF`, the zero flag.
    pub zero: bool,
    /// `NF`, the negative flag.
    pub negative: bool,
}

/// The Minirechner 2i, clock by clock.
///
/// ```
/// # use emulator_2a_lib::machine::{mr2i::{Mr2iMachine, Mr2iProgram}, StepMode};
/// // The answer to everything: (FE) = 42
/// let program: Mr2iProgram = "
///     00000: 00 00001 | 00 | 000 0101 01 | 01 1100 | 0
///     00001: 11 00010 | 00 | 000 0000 01 | 00 0100 | 0
///     00010: 00 00001 | 00 | 000 0000 01 | 00 0101 | 0
///     00011: 00 00100 | 00 | 000 0000 01 | 00 1000 | 0
///     00100: 00 00101 | 00 | 000 0000 01 | 00 1000 | 0
///     00101: 00 00110 | 00 | 001 1110 01 | 01 1100 | 0
///     00110: 00 00000 | 11 | 001 0000 00 | 00 1100 | 0
/// ".parse().unwrap();
/// let mut machine = Mr2iMachine::new();
/// machine.load(program);
/// machine.set_step_mode(StepMode::Assembly);
/// for _ in 0..20 {
///     machine.trigger_key_clock();
/// }
/// assert_eq!(machine.bus().output_fe(), 42);
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct Mr2iMachine {
    /// The microprogram RAM.
    program: Mr2iProgram,
    /// The microprogram register `MPD`.
    word: Mr2iWord,
    /// The address `word` was loaded from.
    address: usize,
    /// `word` was loaded from the RAM, it is not the empty word of a reset.
    fetched: bool,
    /// `R0` to `R7`.
    registers: [u8; 8],
    flags: Mr2iFlags,
    bus: Bus,
    /// `cpubusctr` FF1: set in the second clock of a bus access.
    bus_second_clock: bool,
    /// `cpubusctr` DEVWS: the write strobe. The write takes effect when it ends.
    write_strobe: bool,
    /// The reset stretcher in `cpubusctr`. The CPU stays in reset until both
    /// are set.
    reset_stretch: [bool; 2],
    /// The interrupt flip-flop `IFQ`, set by a rising edge of `CONT`.
    ifq: bool,
    /// `control` FDE: holds `IFQ` clear for one clock after a test found it set.
    interrupt_clear: bool,
    /// `CONT`: the interrupt key or the timer, until the next word executes.
    cont: bool,
    /// `CLOOP`: the CONTINUE key, until the next word executes.
    cloop: bool,
    /// `INTL`: the interrupt line of the bus.
    intl: bool,
    /// The ALU output for the current word.
    alu_output: AluOutput,
    step_mode: StepMode,
    clock_frequency: f64,
    strict_supervision: bool,
    supervision_warnings: Vec<SupervisionWarning>,
    supervision_halt: bool,
}

impl Default for Mr2iMachine {
    fn default() -> Self {
        Mr2iMachine::new()
    }
}

impl Mr2iMachine {
    /// A machine right after a reset, with a looping microprogram.
    pub fn new() -> Self {
        Mr2iMachine::with_bus(Bus::new())
    }

    /// A machine on the given bus, right after a CPU reset. Memory, inputs
    /// and the MR2DA2 keep their state, as when the board gets the 2i design.
    pub fn with_bus(bus: Bus) -> Self {
        let mut machine = Mr2iMachine {
            program: Mr2iProgram::looping(),
            word: Mr2iWord::EMPTY,
            address: 0,
            fetched: false,
            registers: [0; 8],
            flags: Mr2iFlags::default(),
            bus,
            bus_second_clock: false,
            write_strobe: false,
            reset_stretch: [false; 2],
            ifq: false,
            interrupt_clear: false,
            cont: false,
            cloop: false,
            intl: false,
            alu_output: AluOutput::default(),
            step_mode: StepMode::Real,
            clock_frequency: crate::machine::DEFAULT_CLOCK_FREQUENCY,
            strict_supervision: false,
            supervision_warnings: Vec::new(),
            supervision_halt: false,
        };
        machine.cpu_reset();
        machine
    }

    /// Take the bus out of the machine, leaving an empty one.
    pub fn take_bus(&mut self) -> Bus {
        mem::replace(&mut self.bus, Bus::new())
    }

    /// Write `program` into the microprogram RAM, as mcontrol's `ipg write`
    /// does: the CPU is reset and stays at the start. The memory is kept.
    pub fn load(&mut self, program: Mr2iProgram) {
        trace!("Loading new microprogram");
        self.cpu_reset();
        self.program = program;
    }

    /// The microprogram in the microprogram RAM.
    pub const fn program(&self) -> &Mr2iProgram {
        &self.program
    }

    /// The current word and its address, unless the microprogram register
    /// still holds the empty word of a reset.
    pub fn current_word(&self) -> Option<(usize, Mr2iWord)> {
        if self.fetched {
            Some((self.address, self.word))
        } else {
            None
        }
    }

    /// The microprogram register `MPD`: the empty word during a reset.
    pub const fn microprogram_word(&self) -> Mr2iWord {
        self.word
    }

    /// `R0` to `R7`.
    pub const fn registers(&self) -> &[u8; 8] {
        &self.registers
    }

    /// Mutable access to `R0` to `R7`.
    pub fn registers_mut(&mut self) -> &mut [u8; 8] {
        &mut self.registers
    }

    /// The flag register.
    pub const fn flags(&self) -> Mr2iFlags {
        self.flags
    }

    /// The ALU output of the current word: result, `CO`, `ZO` and `NO`.
    pub const fn alu_output(&self) -> &AluOutput {
        &self.alu_output
    }

    /// The connected bus.
    pub const fn bus(&self) -> &Bus {
        &self.bus
    }

    /// Mutable access to the connected bus.
    pub fn bus_mut(&mut self) -> &mut Bus {
        &mut self.bus
    }

    /// `CONT`: the interrupt key or the timer, as the next word sees it.
    pub const fn cont(&self) -> bool {
        self.cont
    }

    /// The interrupt flip-flop `IFQ`.
    pub const fn ifq(&self) -> bool {
        self.ifq
    }

    /// `INT`: `CLOOP` or `INTL` or `IFQ`, as the next word sees it.
    pub const fn int(&self) -> bool {
        self.cloop || self.intl || self.ifq
    }

    pub const fn step_mode(&self) -> StepMode {
        self.step_mode
    }

    /// In [`StepMode::Assembly`], [`Mr2iMachine::trigger_key_clock`] executes
    /// one microinstruction.
    pub fn set_step_mode(&mut self, step_mode: StepMode) {
        self.step_mode = step_mode
    }

    /// The CPU clock frequency, in Hertz.
    pub const fn clock_frequency(&self) -> f64 {
        self.clock_frequency
    }

    /// Set the CPU clock frequency, in Hertz. The emulation is driven by
    /// clocks, so this only changes what is reported.
    pub fn set_clock_frequency(&mut self, clock_frequency: f64) {
        if clock_frequency > 0.0 {
            self.clock_frequency = clock_frequency;
        }
    }

    /// Does a [`SupervisionWarning`] halt the machine?
    pub const fn strict_supervision(&self) -> bool {
        self.strict_supervision
    }

    /// Halt the machine on a [`SupervisionWarning`] instead of only
    /// reporting it.
    pub fn set_strict_supervision(&mut self, strict: bool) {
        self.strict_supervision = strict
    }

    /// The [`SupervisionWarning`]s since the last reset, the first of each kind.
    pub fn supervision_warnings(&self) -> &[SupervisionWarning] {
        &self.supervision_warnings
    }

    /// The 2i has no stop instruction: it runs, unless the emulator's
    /// supervision halted it in strict mode.
    pub fn state(&self) -> State {
        if self.supervision_halt {
            State::ErrorStopped
        } else {
            State::Running
        }
    }

    /// Does the next clock execute the current word? This is the last clock
    /// of a microinstruction, unless the CPU is in reset.
    pub fn is_instruction_done(&self) -> bool {
        !self.is_in_reset() && !self.is_bus_wait()
    }

    /// Press the interrupt key (`continue` in the 2i manual): `CONT` is high
    /// for the next word, and its rising edge sets `IFQ`.
    pub fn trigger_key_interrupt(&mut self) {
        self.raise_cont();
    }

    /// Press the CONTINUE key (`loop` in the 2i manual): `CLOOP` is high for
    /// the next word.
    pub fn trigger_key_continue(&mut self) {
        self.cloop = true;
        self.settle();
    }

    /// `CONT` rises: hold it for the next word and set `IFQ`, unless it is
    /// held clear.
    fn raise_cont(&mut self) {
        self.cont = true;
        if self.is_in_reset() || self.interrupt_clear {
            trace!("Interrupt lost: IFQ is held clear");
        } else {
            self.ifq = true;
        }
        self.settle();
    }

    /// Press the CLK key: one clock, or in [`StepMode::Assembly`] the rest
    /// of the current microinstruction.
    pub fn trigger_key_clock(&mut self) {
        match self.step_mode {
            StepMode::Real => self.trigger_clock_edge(),
            StepMode::Assembly => {
                let mut last = false;
                while !self.is_instruction_step_over(last) {
                    last = self.is_instruction_done();
                    self.trigger_clock_edge();
                }
            }
        }
    }

    /// Is a microinstruction step over, if the clock just emulated was its
    /// last (`last`, [`Mr2iMachine::is_instruction_done`] before that clock)?
    ///
    /// A reset counts as part of the first microinstruction after it, so a
    /// step always ends with a word from the microprogram RAM current.
    pub fn is_instruction_step_over(&self, last: bool) -> bool {
        (last && self.fetched) || self.state() != State::Running
    }

    /// Reset the CPU (the RESET key): registers, flags, the microprogram
    /// register, the interrupt flip-flop and the output registers. As on the
    /// board, the reset lasts two more clocks, then the empty word runs once
    /// before word 0.
    pub fn cpu_reset(&mut self) {
        self.word = Mr2iWord::EMPTY;
        self.address = 0;
        self.fetched = false;
        self.registers = [0; 8];
        self.flags = Mr2iFlags::default();
        self.bus_second_clock = false;
        self.write_strobe = false;
        self.reset_stretch = [false; 2];
        self.ifq = false;
        self.interrupt_clear = false;
        self.cont = false;
        self.cloop = false;
        self.intl = false;
        self.supervision_warnings.clear();
        self.supervision_halt = false;
        self.bus.cpu_reset();
        self.settle();
    }

    /// Reset the machine: the CPU, the inputs, the interrupt timer and the
    /// MR2DA2.
    pub fn master_reset(&mut self) {
        self.cpu_reset();
        self.bus.master_reset();
        self.settle();
    }

    /// Emulate one CPU clock: the rising edge, then the falling edge.
    pub fn trigger_clock_edge(&mut self) {
        self.bus.tick_timer();
        if self.supervision_halt {
            trace!("Ignoring clock. Halted by the emulator's supervision.");
            return;
        }
        if self.bus.take_timer_output() {
            trace!("Timer output: CONT");
            self.raise_cont();
        }
        self.intl = self.bus.interrupt_line();
        self.rising_edge();
        self.falling_edge();
    }

    /// The CPU is held in reset (`EXRES`).
    fn is_in_reset(&self) -> bool {
        !self.reset_stretch[1]
    }

    /// The first clock of a bus access, in which the CPU waits (`WAITST`).
    fn is_bus_wait(&self) -> bool {
        self.word.busen() && !self.bus_second_clock
    }

    /// A read access is on the bus.
    fn is_bus_read(&self) -> bool {
        self.word.busen() && !self.word.buswr()
    }

    /// The address on the bus: the register at address A (`DOA`).
    fn bus_address(&self) -> u8 {
        self.registers[self.word.register_address_a()]
    }

    /// The data the CPU reads from the bus (`MEMDI`), unregistered.
    ///
    /// Without a read access nothing drives it. What the real board reads
    /// then is unknown; the emulator reads 0 and warns, see
    /// [`SupervisionWarning::AluReadsIdleBus`].
    fn bus_data(&self) -> u8 {
        if self.is_bus_read() {
            self.bus.read(self.bus_address())
        } else {
            0
        }
    }

    /// The signal that becomes bit 0 of the next address (`SFLG`).
    fn condition(&self) -> bool {
        match self.word.condition() {
            0b000 => false,
            0b001 => true,
            0b010 => self.cont,
            0b011 => self.flags.carry,
            0b100 => self.alu_output.carry_out(),
            0b101 => self.alu_output.zero_out(),
            0b110 => self.alu_output.negative_out(),
            _ => self.int(),
        }
    }

    /// The address of the next word.
    fn next_address(&self) -> usize {
        (self.word.next_address() & 0b11110 | self.condition() as u8) as usize
    }

    /// Let the ALU settle.
    fn settle(&mut self) {
        let word = self.word;
        let a = if word.maluia() {
            self.bus_data()
        } else {
            self.registers[word.register_address_a()]
        };
        let b = if word.maluib() {
            word.constant()
        } else {
            self.registers[word.register_address_b()]
        };
        let input = AluInput::new(a, b, self.flags.carry);
        self.alu_output = AluOutput::from_input(&input, &word.alu_select());
    }

    /// The rising CLK edge.
    fn rising_edge(&mut self) {
        self.settle();
        let word = self.word;
        let alu = self.alu_output.clone();
        let bus_wait = self.is_bus_wait();
        // `GEN`: the CPU does not wait, so this edge executes the word.
        let generate = !bus_wait;
        let interrupt_test = word.condition() == 0b111;
        let next_address = self.next_address();
        if self.is_in_reset() {
            trace!("CPU in reset");
            self.word = Mr2iWord::EMPTY;
            self.address = 0;
            self.fetched = false;
            self.registers = [0; 8];
            self.flags = Mr2iFlags::default();
            self.ifq = false;
            self.bus_second_clock = false;
            self.write_strobe = false;
        } else {
            if generate {
                if word.mrgwe() {
                    trace!("R{} = {}", word.destination(), alu.output());
                    self.registers[word.destination()] = alu.output();
                }
                if word.maluia() && word.uses_alu_input_a() && !self.is_bus_read() && self.fetched {
                    self.report(SupervisionWarning::AluReadsIdleBus {
                        address: self.address as u8,
                    });
                }
                trace!("Next microprogram address: {:05b}", next_address);
                self.word = self.program.words()[next_address];
                self.address = next_address;
                self.fetched = true;
            }
            // The flag register's clock enable is not gated by WAITST.
            if word.mchflg() {
                self.flags = Mr2iFlags {
                    carry: alu.carry_out(),
                    zero: alu.zero_out(),
                    negative: alu.negative_out(),
                };
            }
            self.bus_second_clock = word.busen() && !self.bus_second_clock;
        }
        if generate {
            self.interrupt_clear = self.ifq && interrupt_test;
            // The keys were held for the word that just executed.
            self.cont = false;
            self.cloop = false;
        }
        // The reset stretcher only advances outside a bus wait.
        if !bus_wait {
            self.reset_stretch = [true, self.reset_stretch[0]];
        }
        if (self.is_in_reset() || self.interrupt_clear) && mem::take(&mut self.ifq) {
            trace!("Clearing IFQ");
        }
        self.settle();
    }

    /// The falling CLK edge: a write strobe that ends writes to the bus.
    fn falling_edge(&mut self) {
        self.settle();
        let word = self.word;
        let strobe = word.busen() && word.buswr() && self.is_bus_wait();
        if self.write_strobe && !strobe {
            let (address, data) = (self.bus_address(), self.alu_output.output());
            trace!("Writing {} to bus address {}", data, address);
            self.bus.write(address, data);
        }
        self.write_strobe = strobe;
        self.settle();
    }

    /// Record `warning` once per kind, and halt in strict mode.
    fn report(&mut self, warning: SupervisionWarning) {
        let known = self
            .supervision_warnings
            .iter()
            .any(|w| mem::discriminant(w) == mem::discriminant(&warning));
        if !known {
            warn!("{}", warning);
            self.supervision_warnings.push(warning);
        }
        if self.strict_supervision {
            self.supervision_halt = true;
        }
    }
}

#[cfg(test)]
mod tests;
