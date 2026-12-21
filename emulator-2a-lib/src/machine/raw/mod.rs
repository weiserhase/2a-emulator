//! The actual emulated machine.
//!
//! The CPU is emulated edge by edge, following the MR2a v1.3.6.1 schematics
//! (sheets `cpu`, `control`, `lfd8c`, `mpram`, `data`, `reg8x8`, `fd8flg`,
//! `cpubusctr`). One call of [`RawMachine::trigger_clock_edge`] is one full CPU
//! clock: the rising edge, then the falling edge. That is what one press and
//! release of the CLK key does on the board in clock-step mode.
//!
//! - **Rising edge:** the synchronous microprogram RAM loads the next word, the
//!   register file and the flag register take the ALU result of the old word,
//!   the opcode register loads, and the bus controller's wait flip-flop toggles.
//!   Nothing of this happens while the CPU waits (`WAITST`): during the first
//!   clock of every bus access, while a `STOP`/`STOPE` opcode is decoded, and
//!   while the PC or the SP points into the I/O area (`ERR`).
//! - **Falling edge:** data from the bus is sampled into `MEMDI`, and a write
//!   strobe that ends latches its data into RAM or the I/O device.
//!
//! The analysis this follows is in `docs/minirechner/findings/cycle-accuracy*.md`.

use log::{trace, warn};
#[cfg(test)]
use proptest_derive::Arbitrary;

use std::{fmt, mem};

mod signals;

use super::{
    AluInput, AluOutput, Bus, Instruction, InstructionRegister, MicroprogramRam, Register,
    RegisterNumber, Word,
};
use crate::{
    machine::MISR,
    parser::{Programsize, Stacksize},
};
pub use signals::Signals;

/// A marker for an Interrupt.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(test, derive(Arbitrary))]
pub struct Interrupt;

/// State of the machine.
///
/// On the hardware the clock keeps running in every state: a halted CPU simply
/// waits. The state is therefore derived from the CPU's signals rather than
/// stored.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
#[cfg_attr(test, derive(Arbitrary))]
pub enum State {
    /// The CPU fetched a `STOP` (0x01) opcode and waits for the CONTINUE key.
    Stopped,
    /// One of:
    /// - The CPU fetched a `STOPE` (0x00) opcode. The board blinks the PC.
    ///   The CONTINUE key goes on, as after `STOP`.
    /// - The PC or the SP points into the I/O area at `0xF0` and above (the
    ///   hardware's `ERR` signal). Only a reset leaves this.
    /// - The emulator halted on a [`SupervisionWarning`] in strict mode. Only
    ///   a reset leaves this.
    ErrorStopped,
    /// Machine is running.
    Running,
}

/// A limit the emulator supervises although the Minirechner 2a does not.
///
/// The hardware only halts when the PC or the SP points into the I/O area at
/// `0xF0` and above (see `reg8x8` in the schematics). The limits from
/// `*PROGRAMSIZE` and `*STACKSIZE` are checked by the emulator alone. They only
/// halt the machine in strict mode, see [`RawMachine::set_strict_supervision`].
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum SupervisionWarning {
    /// The PC went past the end of the program given by `*PROGRAMSIZE`.
    ProgramCounterBeyondProgram {
        /// The offending program counter.
        pc: u8,
        /// The largest program counter allowed by `*PROGRAMSIZE`.
        programsize: u8,
    },
    /// The SP went below the stack area reserved by `*STACKSIZE`.
    StackPointerBelowStack {
        /// The offending stack pointer.
        sp: u8,
        /// The configured stack size.
        stacksize: Stacksize,
    },
    /// The SP points into the program, so a push overwrites code or data.
    StackPointerInProgram {
        /// The offending stack pointer.
        sp: u8,
        /// The program occupies the addresses below this one.
        programsize: u8,
    },
    /// The program writes the interrupt timer (`0xFC`/`0xFD`) faster than the
    /// timer runs out.
    ///
    /// On the board every write to `0xFC` or `0xFD` restarts the timer, so the
    /// timer interrupt never fires (see `timer` in the schematics). The
    /// emulator's timer is not restarted by writes yet, so it still fires.
    TimerRestartedBeforeInterrupt {
        /// Clocks between the last two writes to the timer.
        interval: u64,
        /// Clocks one timer period takes on the board, at the configured
        /// clock frequency.
        period: u64,
    },
    /// A Minirechner 2i word takes ALU input A from the bus (`MALUIA`)
    /// without reading from it (`BUSEN` and not `BUSWR`).
    ///
    /// The 2i has no data register, so nothing drives the data the ALU sees.
    /// What the real board reads there is unknown; the emulator reads 0.
    AluReadsIdleBus {
        /// The microprogram address of the word.
        address: u8,
    },
}

impl fmt::Display for SupervisionWarning {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            SupervisionWarning::ProgramCounterBeyondProgram { pc, programsize } => write!(
                f,
                "The PC (0x{:02X}) went past the program size (0x{:02X}). \
                 The real Minirechner does not check this.",
                pc, programsize
            ),
            SupervisionWarning::StackPointerBelowStack { sp, stacksize } => write!(
                f,
                "The SP (0x{:02X}) went below the stack of {} bytes set by '*STACKSIZE'. \
                 The real Minirechner does not check this.",
                sp, stacksize
            ),
            SupervisionWarning::StackPointerInProgram { sp, programsize } => write!(
                f,
                "The SP (0x{:02X}) points into the program at 0x00 to 0x{:02X}, \
                 so the stack overwrites it. The real Minirechner does not check this.",
                sp,
                programsize.saturating_sub(1)
            ),
            SupervisionWarning::TimerRestartedBeforeInterrupt { interval, period } => write!(
                f,
                "The program writes the timer (0xFC/0xFD) every {} clocks, but one timer period \
                 takes {} clocks. On the real Minirechner every write restarts the timer, so its \
                 interrupt never fires. The emulator's timer still fires.",
                interval, period
            ),
            SupervisionWarning::AluReadsIdleBus { address } => write!(
                f,
                "Word {:05b} takes ALU input A from the bus (MALUIA) without a bus read \
                 (BUSEN=1, BUSWR=0). What the real Minirechner reads there is unknown, \
                 the emulator reads 0.",
                address
            ),
        }
    }
}

/// The opcode register is cleared to this value (`lfd8c`), which decodes as a NOP.
const OPCODE_CLEARED: u8 = 0x02;

/// The clock of the interrupt timer on the board, in Hertz. It is fixed,
/// whatever the CPU clock is set to (`minirechner`: `TIMER.TCK` is `BRCLK`).
const TIMER_CLOCK_FREQUENCY: f64 = 7_372_800.0;

/// Watches the writes to the interrupt timer, for
/// [`SupervisionWarning::TimerRestartedBeforeInterrupt`].
#[derive(Debug, Clone, Copy, PartialEq, Default)]
struct TimerWatch {
    /// Clocks since the last write to the timer, while it is on.
    since_write: u64,
    /// Clocks the timer has been on without running out on the board,
    /// because writes kept restarting it.
    starved: u64,
    /// Writes in a row that came before the timer ran out.
    early_writes: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RawMachine {
    /// The microprogram RAM. Its address is the one of the word in [`Self::word`]
    /// (`MPAD`).
    microprogram_ram: MicroprogramRam,
    /// The microinstruction register `MPD`. It holds the empty word while the
    /// CPU is in reset, and for one clock after it.
    word: Word,
    /// The register block. Containing the 8 registers.
    register: Register,
    /// The opcode as the rest of the CPU sees it (`lfd8c` output Q).
    ///
    /// The opcode register is transparent: while a fetch word is current, it
    /// shows the byte on the bus, before the fetch is committed. It is cleared
    /// to 0x02 by a reset, by the `clr` words and by the CONTINUE key.
    instruction_register: InstructionRegister,
    /// The stored half of the opcode register (`lfd8c` FQ).
    opcode_latch: u8,
    /// The state of the bus.
    bus: Bus,
    /// The data register `MEMDI`: the bus data sampled at the last falling edge
    /// of a read access.
    memdi: u8,
    /// `cpubusctr` FF1: set in the second clock of a bus access. Every access
    /// takes two clocks, whatever the address.
    bus_second_clock: bool,
    /// `cpubusctr` DEVWS: the write strobe. The write takes effect when it ends.
    write_strobe: bool,
    /// The edge interrupt flip-flop `IFQ`.
    pending_edge_interrupt: Option<Interrupt>,
    /// `control` FDE: clears `IFQ` for one clock after an interrupt test found
    /// it set. An edge arriving in that clock is lost.
    interrupt_clear: bool,
    /// The level interrupt input `INTL`.
    pending_level_interrupt: Option<Interrupt>,
    /// The CONTINUE key synchroniser in `control`: FDC, FD, FD.
    continue_sync: [bool; 3],
    /// The reset stretcher in `cpubusctr` (two flip-flops). The CPU stays in
    /// reset (`EXRES`) until both are set, i.e. for two clocks after a reset.
    reset_stretch: [bool; 2],
    /// Output of the ALU for the current word.
    alu_output: AluOutput,
    /// Stacksize, for stacksize supervision.
    stacksize: Stacksize,
    /// Programsize, for program counter supervision.
    programsize: Programsize,
    /// Halt on a [`SupervisionWarning`] instead of only reporting it.
    strict_supervision: bool,
    /// The supervision warnings since the last reset, one of each kind.
    supervision_warnings: Vec<SupervisionWarning>,
    /// Halted by a [`SupervisionWarning`] in strict mode.
    supervision_halt: bool,
    /// The CPU clock frequency, in Hertz. Only used to relate the CPU clock to
    /// the timer's own clock.
    clock_frequency: f64,
    /// Watches the writes to the interrupt timer.
    timer_watch: TimerWatch,
}

/// The values of the combinational logic before an edge.
struct Settled {
    busen: bool,
    buswr: bool,
    write_enable: bool,
    flag_write: bool,
    destination: RegisterNumber,
    address: u8,
    next_address: usize,
    opcode: u8,
    opcode_enable: bool,
    opcode_clear: bool,
    bus_wait: bool,
    /// `GEN`: the CPU is not waiting, so this edge executes the word.
    generate: bool,
    interrupt_test: bool,
}

impl RawMachine {
    /// Create a new machine. It is in the state right after a reset, see
    /// [`RawMachine::cpu_reset`].
    pub const fn new() -> Self {
        RawMachine {
            microprogram_ram: MicroprogramRam::new(),
            word: Word::empty(),
            register: Register::new(),
            instruction_register: InstructionRegister::new(),
            opcode_latch: OPCODE_CLEARED,
            bus: Bus::new(),
            memdi: 0,
            bus_second_clock: false,
            write_strobe: false,
            pending_edge_interrupt: None,
            interrupt_clear: false,
            pending_level_interrupt: None,
            continue_sync: [false; 3],
            reset_stretch: [false; 2],
            alu_output: AluOutput::default(),
            stacksize: Stacksize::default(),
            programsize: Programsize::default(),
            strict_supervision: false,
            supervision_warnings: Vec::new(),
            supervision_halt: false,
            clock_frequency: crate::machine::DEFAULT_CLOCK_FREQUENCY,
            timer_watch: TimerWatch {
                since_write: 0,
                starved: 0,
                early_writes: 0,
            },
        }
    }

    /// The CPU clock frequency, in Hertz.
    pub const fn clock_frequency(&self) -> f64 {
        self.clock_frequency
    }

    /// Set the CPU clock frequency, in Hertz.
    ///
    /// The emulation is driven by clocks, not by time. This only relates the
    /// CPU clock to the interrupt timer's fixed 7.3728 MHz clock, for
    /// [`SupervisionWarning::TimerRestartedBeforeInterrupt`].
    pub fn set_clock_frequency(&mut self, clock_frequency: f64) {
        if clock_frequency > 0.0 {
            self.clock_frequency = clock_frequency;
        }
    }

    /// Get a reference to the contained register block.
    pub const fn registers(&self) -> &Register {
        &self.register
    }

    /// Get a reference to the connected bus.
    pub const fn bus(&self) -> &Bus {
        &self.bus
    }

    /// State of the machine.
    pub fn state(&self) -> State {
        if self.supervision_halt || self.is_error() {
            State::ErrorStopped
        } else if self.is_stop_decoded() && !self.is_continue_pending() {
            // STOPE (0x00) blinks the PC on the board: an error stop, but one
            // the CONTINUE key leaves like STOP (0x01).
            if self.instruction_register.get_raw() == 0x00 {
                State::ErrorStopped
            } else {
                State::Stopped
            }
        } else {
            State::Running
        }
    }

    /// Get a reference to the opcode the CPU currently works with.
    ///
    /// Like the LEDs on the board, this shows a newly fetched opcode as soon
    /// as it is on the bus, before the fetch is committed.
    pub const fn word(&self) -> &Instruction {
        self.instruction_register.get()
    }

    /// The current microprogram word (`MPD`).
    pub const fn microprogram_word(&self) -> &Word {
        &self.word
    }

    /// The address of the current microprogram word (`MPAD`).
    pub const fn microprogram_address(&self) -> usize {
        self.microprogram_ram.get_address()
    }

    /// Get the maximum allowed stacksize, if set.
    pub const fn stacksize(&self) -> Stacksize {
        self.stacksize
    }

    /// Set the maximum allowed stacksize
    pub fn set_stacksize(&mut self, stacksize: Stacksize) {
        self.stacksize = stacksize
    }

    /// Get the maximum allowed value for the program counter (PC), the program size.
    pub const fn programsize(&self) -> Programsize {
        self.programsize
    }

    /// Set the maximum allowed program counter value.
    pub fn set_programsize(&mut self, programsize: Programsize) {
        self.programsize = programsize
    }

    /// Does a [`SupervisionWarning`] halt the machine?
    pub const fn strict_supervision(&self) -> bool {
        self.strict_supervision
    }

    /// Halt the machine on a [`SupervisionWarning`], like older versions of the
    /// emulator did, instead of only reporting it. Off by default, because the
    /// real Minirechner does not halt there.
    pub fn set_strict_supervision(&mut self, strict: bool) {
        self.strict_supervision = strict
    }

    /// The [`SupervisionWarning`]s since the last reset, the first of each kind.
    pub fn supervision_warnings(&self) -> &[SupervisionWarning] {
        &self.supervision_warnings
    }

    /// Trigger a key edge interrupt.
    pub fn trigger_key_edge_interrupt(&mut self) {
        trace!("Key edge interrupt fired, checking control registers..");
        if self.bus.is_key_edge_int_enabled() {
            trace!("Key edge interrupt triggered successfully.");
            self.latch_edge_interrupt();
            // TODO: I don't actually know when this needs setting. See #34
            self.bus_mut()
                .misr_mut()
                .insert(MISR::KEY_INTERRUPT_PENDING);
        }
        // TODO: I don't actually know when this needs setting. See #34
        self.bus_mut()
            .misr_mut()
            .insert(MISR::KEY_INTERRUPT_REQUEST_ACTIVE);
    }

    /// Set the edge interrupt flip-flop, unless it is held clear.
    ///
    /// `IFQ` is clocked by the interrupt edge itself, so an edge is never missed
    /// because of the CPU clock. It is lost only during a reset and in the clock
    /// after an interrupt test that found `IFQ` set.
    fn latch_edge_interrupt(&mut self) {
        if self.is_in_reset() || self.interrupt_clear {
            trace!("Edge interrupt lost: the interrupt flip-flop is held clear");
        } else {
            self.pending_edge_interrupt = Some(Interrupt);
        }
    }

    /// Trigger the `CONTINUE` key.
    ///
    /// On the hardware this clears the opcode register for two clocks. A CPU
    /// stopped by `STOP` (0x01) or `STOPE` (0x00) then commits the stop opcode
    /// as a NOP and goes on with the next instruction. Pressed while a program
    /// runs, it clears the opcode in the middle of the current instruction, as
    /// on the board.
    pub fn trigger_key_continue(&mut self) {
        if !self.continue_sync[2] {
            self.continue_sync[0] = true;
        }
    }

    /// Get mutable access to the underlying registers.
    pub fn registers_mut(&mut self) -> &mut Register {
        &mut self.register
    }

    /// Get mutable access to the underlying bus.
    pub fn bus_mut(&mut self) -> &mut Bus {
        &mut self.bus
    }

    /// Get a reference to the underlying [`Signals`] of the machine.
    pub fn signals(&self) -> Signals<'_> {
        Signals::from(self)
    }

    /// Has the current instruction finished?
    ///
    /// This is `true` where the board's instruction step stops (`NEXTCMD`): the
    /// fetch word of the next instruction is current and its bus wait is over,
    /// so the next clock commits the next opcode.
    pub fn is_instruction_done(&self) -> bool {
        self.word.contains(Word::MAC3)
            && !self.is_bus_wait()
            && !self.is_stop_decoded()
            && !self.is_error()
    }

    /// Reset the program execution (the RESET key).
    ///
    /// This resets:
    ///  - The CPU registers and flags
    ///  - The microprogram word and the opcode register
    ///  - The output register
    ///  - The MICR
    ///  - The UCR
    ///  - Pending interrupts (both edge and level)
    ///  - The supervision warnings
    ///
    /// As on the board, the reset is stretched by two clocks, and one empty
    /// microinstruction runs before word 0.0. So the first instruction starts
    /// three clocks after the reset.
    pub fn cpu_reset(&mut self) {
        self.word = Word::empty();
        self.microprogram_ram.reset();
        self.register.reset();
        self.opcode_latch = OPCODE_CLEARED;
        self.bus_second_clock = false;
        self.write_strobe = false;
        self.pending_edge_interrupt = None;
        self.interrupt_clear = false;
        self.pending_level_interrupt = None;
        self.continue_sync = [false; 3];
        self.reset_stretch = [false; 2];
        self.supervision_warnings.clear();
        self.supervision_halt = false;
        // A CPU reset restarts the timer on the board.
        self.timer_watch = TimerWatch::default();
        self.bus.cpu_reset();
        self.settle();
    }

    /// Reset the machine.
    ///
    /// On top of the [`RawMachine::cpu_reset`], the following will be reset:
    ///  - The input register
    ///  - The interrupt timer configuration
    ///  - The [`Board`][crate::machine::Board]
    pub fn master_reset(&mut self) {
        self.cpu_reset();
        self.bus.master_reset();
    }

    /// Emulate one CPU clock: the rising edge, then the falling edge.
    pub fn trigger_clock_edge(&mut self) {
        // The interrupt timer is a counter in hardware: it counts every clock,
        // including the ones in which the CPU waits or is halted.
        self.bus.tick_timer();
        if self.bus.timer_period_ticks().is_some() {
            self.timer_watch.since_write += 1;
        } else {
            self.timer_watch = TimerWatch::default();
        }
        if self.supervision_halt {
            trace!("Ignoring clock. Halted by the emulator's supervision.");
            return;
        }
        // The interrupt inputs, between the last falling and this rising edge.
        if self.bus.take_edge_interrupt().is_some() {
            self.latch_edge_interrupt();
        }
        self.pending_level_interrupt = self.bus.get_level_interrupt();
        self.rising_edge();
        self.falling_edge();
    }

    /// Check the stackpointer the way the hardware does: it must not point
    /// into the I/O area at `0xF0` and above.
    pub fn is_stackpointer_valid(&self) -> bool {
        *self.register.get(RegisterNumber::R5) < 0xF0
    }

    /// Check the stackpointer against `*STACKSIZE`, which only the emulator
    /// supervises: it must not enter the area right below the stack.
    pub fn is_stackpointer_within_stacksize(&self) -> bool {
        let sp = *self.register.get(RegisterNumber::R5);
        match self.stacksize {
            Stacksize::_0 => true,
            Stacksize::_16 => sp <= 0xD0 || sp >= 0xDF,
            Stacksize::_32 => sp <= 0xC0 || sp >= 0xCF,
            Stacksize::_48 => sp <= 0xB0 || sp >= 0xBF,
            Stacksize::_64 => sp <= 0xA0 || sp >= 0xAF,
            Stacksize::NotSet => unreachable!("BUG: The stacksize must never be UNSET"),
        }
    }

    /// Does the stackpointer point into the program, as far as `*PROGRAMSIZE`
    /// tells? Only the emulator supervises this.
    pub fn is_stackpointer_in_program(&self) -> bool {
        let sp = *self.register.get(RegisterNumber::R5);
        match self.programsize {
            Programsize::Size(n) => sp < n,
            _ => false,
        }
    }

    /// Check the program counter (PC) the way the hardware does: it must not
    /// point into the I/O area at `0xF0` and above.
    pub fn is_program_counter_valid(&self) -> bool {
        *self.register.get(RegisterNumber::R3) < 0xF0
    }

    /// Check the program counter (PC) against `*PROGRAMSIZE`, which only the
    /// emulator supervises.
    pub fn is_program_counter_within_programsize(&self) -> bool {
        let pc = *self.register.get(RegisterNumber::R3);
        if let Programsize::Size(ref n) = &self.programsize {
            // XXX: How exactly does the original compare these values?
            pc <= *n
        } else {
            trace!("The program size is auto: Assuming that no program has been loaded!");
            // If no program is loaded, the program counter can only be zero
            pc == 0
        }
    }

    /// `EXRES`: the CPU is held in reset.
    fn is_in_reset(&self) -> bool {
        !self.reset_stretch[1]
    }

    /// `ERR`: the PC or the SP points into the I/O area.
    fn is_error(&self) -> bool {
        !self.is_stackpointer_valid() || !self.is_program_counter_valid()
    }

    /// The opcode register decodes `STOP` (0x01) or `STOPE` (0x00).
    fn is_stop_decoded(&self) -> bool {
        self.instruction_register.get_raw() >> 1 == 0
    }

    /// The CONTINUE key was pressed, and the opcode register is about to be
    /// cleared.
    fn is_continue_pending(&self) -> bool {
        self.continue_sync[0] || self.continue_sync[1]
    }

    /// The first clock of a bus access, in which the CPU waits.
    fn is_bus_wait(&self) -> bool {
        self.word.contains(Word::BUSEN) && !self.bus_second_clock
    }

    /// Let the combinational logic settle: the opcode register output and the
    /// ALU.
    fn settle(&mut self) {
        let word = self.word;
        let opcode_clear = self.is_in_reset()
            || (word.contains(Word::MAC1) && word.contains(Word::MAC2))
            || self.continue_sync[1];
        let opcode_enable = word.contains(Word::MAC0) && word.contains(Word::MAC2);
        let opcode = if opcode_clear {
            OPCODE_CLEARED
        } else if opcode_enable {
            self.memdi
        } else {
            self.opcode_latch
        };
        self.instruction_register.set_raw(opcode);
        let signals = self.signals();
        let input_a = if signals.maluia() {
            self.memdi
        } else {
            *self.register.get(signals.selected_register_a())
        };
        let input_b = if signals.maluib() {
            signals.alu_input_b_constant()
        } else {
            *self.register.get(signals.selected_register_b())
        };
        let input = AluInput::new(input_a, input_b, signals.carry_flag());
        let output = AluOutput::from_input(&input, &signals.alu_select());
        self.alu_output = output;
    }

    /// Settle, and collect what the next edge needs.
    fn settled(&mut self) -> Settled {
        self.settle();
        let signals = self.signals();
        let word = self.word;
        let bus_wait = self.is_bus_wait();
        let opcode = self.instruction_register.get_raw();
        Settled {
            busen: signals.busen(),
            buswr: signals.buswr(),
            write_enable: signals.mrgwe(),
            flag_write: signals.mchflg(),
            destination: signals.selected_register_for_writing(),
            address: *self.register.get(signals.selected_register_a()),
            next_address: signals.next_microprogram_address(),
            opcode,
            opcode_enable: word.contains(Word::MAC0) && word.contains(Word::MAC2),
            opcode_clear: self.is_in_reset()
                || (word.contains(Word::MAC1) && word.contains(Word::MAC2))
                || self.continue_sync[1],
            bus_wait,
            generate: !(bus_wait || self.is_stop_decoded() || self.is_error()),
            interrupt_test: signals.mac0() && signals.mac1() && signals.na0(),
        }
    }

    /// The rising CLK edge.
    fn rising_edge(&mut self) {
        let now = self.settled();
        let alu = self.alu_output.clone();
        if self.is_in_reset() {
            trace!("CPU in reset");
            self.word = Word::empty();
            self.microprogram_ram.reset();
            self.register.reset();
            self.opcode_latch = OPCODE_CLEARED;
            self.pending_edge_interrupt = None;
            self.bus_second_clock = false;
            self.write_strobe = false;
        } else {
            if now.generate {
                trace!("New MP_RAM address: {}", now.next_address);
                self.microprogram_ram.set_address(now.next_address);
                self.word = MicroprogramRam::CONTENT[now.next_address];
                self.write_registers(&now, &alu);
                if now.opcode_enable && !now.opcode_clear {
                    self.commit_opcode(now.opcode);
                }
            }
            // The opcode register's clock enable is not gated by GEN.
            if now.opcode_clear {
                self.opcode_latch = OPCODE_CLEARED;
            } else if now.opcode_enable {
                self.opcode_latch = now.opcode;
            }
            self.bus_second_clock = now.busen && !self.bus_second_clock;
        }
        if now.generate {
            self.interrupt_clear = self.pending_edge_interrupt.is_some() && now.interrupt_test;
        }
        // The CONTINUE synchroniser: a two clock pulse on its second flip-flop.
        let [first, second, _] = self.continue_sync;
        self.continue_sync = [first, first, second];
        if self.continue_sync[2] {
            self.continue_sync[0] = false;
        }
        // The reset stretcher only advances outside a bus wait.
        if !now.bus_wait {
            self.reset_stretch = [true, self.reset_stretch[0]];
        }
        if self.is_in_reset() || self.interrupt_clear {
            if self.pending_edge_interrupt.take().is_some() {
                trace!("Clearing edge interrupt");
            }
        }
        if self.settled().opcode_clear {
            self.opcode_latch = OPCODE_CLEARED;
        }
        self.settle();
    }

    /// Write the ALU result of the word that was current before this edge.
    fn write_registers(&mut self, now: &Settled, alu: &AluOutput) {
        let flags =
            alu.carry_out() as u8 | (alu.zero_out() as u8) << 1 | (alu.negative_out() as u8) << 2;
        let flags_into_r4 = now.write_enable && now.destination == RegisterNumber::R4;
        if now.write_enable {
            let mut value = alu.output();
            if flags_into_r4 && now.flag_write {
                // `fd8flg`: when the flags are loaded from the ALU (FWE), they
                // win over the value written. Only IE (bit 3) is taken from it.
                value = (value & 0x08) | flags;
            }
            trace!("Updating register {:?} with {:?}", now.destination, value);
            self.register.set(now.destination, value);
        }
        if now.flag_write && !flags_into_r4 {
            trace!("Updating flags: {:03b}", flags);
            let r4 = *self.register.get(RegisterNumber::R4);
            self.register.set(RegisterNumber::R4, (r4 & 0x08) | flags);
        }
        if now.write_enable {
            if !self.is_stackpointer_valid() {
                warn!("Stackpointer became invalid");
            }
            if !self.is_program_counter_valid() {
                warn!("Program counter became invalid");
            }
            self.check_emulator_limits(now.destination);
        }
    }

    /// A fetch commits `opcode`.
    fn commit_opcode(&mut self, opcode: u8) {
        trace!("Next instruction: 0x{:02X}", opcode);
        // RETI is 0x2C to 0x2F: the low two bits are not decoded.
        if opcode & 0xFC == 0x2C {
            // We need to clear some MISR flags once the program returns from interrupt
            trace!("RETI detected. Removing MISR flags");
            // TODO: I don't actually know when this needs setting. See #34
            self.bus_mut().misr_mut().remove(
                MISR::KEY_INTERRUPT_PENDING
                    | MISR::KEY_INTERRUPT_REQUEST_ACTIVE
                    | MISR::TIMER_INTERRUPT_PENDING
                    | MISR::TIMER_INTERRUPT_REQUEST_ACTIVE
                    | MISR::BUS_INTERRUPT_PENDING
                    | MISR::BUS_INTERRUPT_REQUEST_ACTIVE,
            );
        }
    }

    /// The falling CLK edge: bus reads are sampled and writes take effect.
    fn falling_edge(&mut self) {
        let now = self.settled();
        let was_stopped = self.is_stop_decoded();
        let data = self.alu_output.output();
        if now.busen && !now.buswr {
            self.memdi = self.bus.read(now.address);
            trace!(
                "Reading {:?} from bus address {:?}",
                self.memdi,
                now.address
            );
        }
        let strobe = now.busen && now.buswr && now.bus_wait;
        if self.write_strobe && !strobe {
            trace!("Writing {} to bus address {}", data, now.address);
            self.bus.write(now.address, data);
            if now.address == 0xFC || now.address == 0xFD {
                self.check_timer_write();
            }
        }
        self.write_strobe = strobe;
        self.settle();
        if !was_stopped && self.is_stop_decoded() && !self.is_continue_pending() {
            warn!(
                "Read the opcode 0x{:02X}. Halting.",
                self.instruction_register.get_raw()
            );
        }
    }

    /// A write to the timer restarts it on the board. Report when the writes
    /// keep the timer from ever running out.
    ///
    /// A program sets the timer up with a few writes in a row, so a single
    /// early write is no problem. It is reported once the timer has been on
    /// for a whole period, and still never ran out.
    fn check_timer_write(&mut self) {
        let since_write = mem::take(&mut self.timer_watch.since_write);
        let period_ticks = match self.bus.timer_period_ticks() {
            Some(period) => period as f64,
            None => {
                self.timer_watch = TimerWatch::default();
                return;
            }
        };
        let ticks_per_clock = TIMER_CLOCK_FREQUENCY / self.clock_frequency;
        if since_write as f64 * ticks_per_clock >= period_ticks {
            // The timer ran out before this write: no starvation.
            self.timer_watch = TimerWatch::default();
            return;
        }
        self.timer_watch.starved += since_write;
        self.timer_watch.early_writes += 1;
        if self.timer_watch.early_writes >= 2
            && self.timer_watch.starved as f64 * ticks_per_clock >= period_ticks
        {
            self.report(SupervisionWarning::TimerRestartedBeforeInterrupt {
                interval: since_write,
                period: (period_ticks / ticks_per_clock).ceil() as u64,
            });
        }
    }

    /// Check the limits the hardware ignores, after `written` was written.
    fn check_emulator_limits(&mut self, written: RegisterNumber) {
        if written == RegisterNumber::R5 && self.is_stackpointer_in_program() {
            let programsize = match self.programsize {
                Programsize::Size(n) => n,
                _ => 0,
            };
            self.report(SupervisionWarning::StackPointerInProgram {
                sp: *self.register.get(RegisterNumber::R5),
                programsize,
            });
        }
        if !self.is_stackpointer_within_stacksize() {
            self.report(SupervisionWarning::StackPointerBelowStack {
                sp: *self.register.get(RegisterNumber::R5),
                stacksize: self.stacksize,
            });
        }
        if !self.is_program_counter_within_programsize() {
            let programsize = match self.programsize {
                Programsize::Size(n) => n,
                _ => 0,
            };
            self.report(SupervisionWarning::ProgramCounterBeyondProgram {
                pc: *self.register.get(RegisterNumber::R3),
                programsize,
            });
        }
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
mod tests {
    use super::*;
    use proptest::prelude::*;

    /// A machine in some arbitrary state, reached by running random bytes.
    fn scrambled(bytes: &[u8], clocks: usize, registers: [u8; 8]) -> RawMachine {
        let mut machine = RawMachine::new();
        for (address, byte) in bytes.iter().enumerate() {
            machine.bus_mut().memory_mut()[address] = *byte;
        }
        for _ in 0..clocks {
            machine.trigger_clock_edge();
        }
        for (number, value) in registers.iter().enumerate() {
            machine.registers_mut().set(
                <RegisterNumber as enum_primitive::FromPrimitive>::from_usize(number).unwrap(),
                *value,
            );
        }
        machine.trigger_key_continue();
        machine
    }

    proptest! {
        #[test]
        fn cpu_reset_restores_the_power_up_state(
            bytes in proptest::collection::vec(any::<u8>(), 0..64),
            clocks in 0..200_usize,
            registers in any::<[u8; 8]>(),
        ) {
            let mut machine = scrambled(&bytes, clocks, registers);
            machine.cpu_reset();
            let fresh = RawMachine::new();
            assert_eq!(machine.word, fresh.word);
            assert_eq!(machine.register, fresh.register);
            assert_eq!(machine.word(), fresh.word());
            assert_eq!(machine.opcode_latch, fresh.opcode_latch);
            assert_eq!(machine.pending_edge_interrupt, None);
            assert_eq!(machine.pending_level_interrupt, None);
            assert_eq!(machine.interrupt_clear, false);
            assert_eq!(machine.continue_sync, [false; 3]);
            assert_eq!(machine.reset_stretch, [false; 2]);
            assert_eq!(machine.bus_second_clock, false);
            assert_eq!(machine.write_strobe, false);
            assert_eq!(machine.state(), State::Running);
        }

        #[test]
        fn stacksize_is_never_reset(
            bytes in proptest::collection::vec(any::<u8>(), 0..64),
            clocks in 0..200_usize,
            registers in any::<[u8; 8]>(),
            stacksize in any::<Stacksize>(),
        ) {
            prop_assume!(stacksize != Stacksize::NotSet);
            let mut machine = scrambled(&bytes, clocks, registers);
            machine.set_stacksize(stacksize);
            machine.cpu_reset();
            assert_eq!(machine.stacksize, stacksize);
            machine.master_reset();
            assert_eq!(machine.stacksize, stacksize);
        }
    }

    #[test]
    fn the_first_word_runs_three_clocks_after_a_reset() {
        let mut machine = RawMachine::new();
        machine.cpu_reset();
        for _ in 0..2 {
            assert!(machine.is_in_reset());
            machine.trigger_clock_edge();
            assert_eq!(machine.word, Word::empty());
        }
        // The empty word runs once.
        assert!(!machine.is_in_reset());
        machine.trigger_clock_edge();
        assert_eq!(machine.word, MicroprogramRam::CONTENT[0]);
    }
}
