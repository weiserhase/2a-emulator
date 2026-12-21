//! One machine for both designs of the Minirechner board.
use std::{fmt, mem, path::Path};

use super::{
    mr2i::{Mr2iMachine, Mr2iProgram},
    Bus, Machine, MachineConfig, State, StepMode, SupervisionWarning, UioPin,
};
use crate::compiler::ByteCode;

/// The CPU the FPGA of the Minirechner board runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Architecture {
    /// The Minirechner 2a: assembly programs on a fixed microprogram.
    Mr2a,
    /// The Minirechner 2i: a microprogram of 32 words, written by the user.
    Mr2i,
}

impl Architecture {
    /// The architecture a program file is for, by its extension: `.2i` files
    /// are microprograms for the 2i, everything else is assembly for the 2a.
    ///
    /// ```
    /// # use emulator_2a_lib::machine::Architecture;
    /// assert_eq!(Architecture::of_file("answer.2i"), Architecture::Mr2i);
    /// assert_eq!(Architecture::of_file("ANSWER.2I"), Architecture::Mr2i);
    /// assert_eq!(Architecture::of_file("fan.asm"), Architecture::Mr2a);
    /// ```
    pub fn of_file<P: AsRef<Path>>(path: P) -> Self {
        match path.as_ref().extension().and_then(|e| e.to_str()) {
            Some(extension) if extension.eq_ignore_ascii_case("2i") => Architecture::Mr2i,
            _ => Architecture::Mr2a,
        }
    }

    /// What one instruction is on this architecture, as a step mode name.
    pub const fn instruction_name(&self) -> &'static str {
        match self {
            Architecture::Mr2a => "Assembly",
            Architecture::Mr2i => "Microinstruction",
        }
    }
}

impl fmt::Display for Architecture {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Architecture::Mr2a => write!(f, "Minirechner 2a"),
            Architecture::Mr2i => write!(f, "Minirechner 2i"),
        }
    }
}

/// A Minirechner board running either design.
///
/// Both designs share the [`Bus`]: memory, input and output registers, the
/// interrupt timer and the MR2DA2 extension board. Switching the design
/// keeps it, as reconfiguring the FPGA of the board does.
///
/// ```
/// # use emulator_2a_lib::machine::{AnyMachine, Architecture, MachineConfig, StepMode};
/// let mut machine = AnyMachine::new(Architecture::Mr2a, MachineConfig::default());
/// machine.set_input_fc(7);
/// machine.load_mr2i("00000: 00 00000 | 00 | 000 1100 01 | 01 1100 | 0".parse().unwrap());
/// assert_eq!(machine.architecture(), Architecture::Mr2i);
/// // The inputs stay
/// assert_eq!(machine.bus().read(0xFC), 7);
/// ```
#[derive(Debug, Clone, PartialEq)]
pub enum AnyMachine {
    Mr2a(Machine),
    Mr2i(Mr2iMachine),
}

impl AnyMachine {
    /// A machine of `architecture`, configured with `config`.
    pub fn new(architecture: Architecture, config: MachineConfig) -> Self {
        let mut machine = match architecture {
            Architecture::Mr2a => AnyMachine::Mr2a(Machine::new(MachineConfig::default())),
            Architecture::Mr2i => AnyMachine::Mr2i(Mr2iMachine::new()),
        };
        machine.apply_configuration(config);
        machine
    }

    /// Set everything `config` describes.
    pub fn apply_configuration(&mut self, config: MachineConfig) {
        self.set_input_fc(config.input_fc);
        self.set_input_fd(config.input_fd);
        self.set_input_fe(config.input_fe);
        self.set_input_ff(config.input_ff);
        self.set_digital_input1(config.digital_input1);
        self.set_temp(config.temp);
        self.set_jumper1(config.jumper1);
        self.set_jumper2(config.jumper2);
        self.set_analog_input1(config.analog_input1);
        self.set_analog_input2(config.analog_input2);
        self.set_universal_input_output1(config.universal_input_output1);
        self.set_universal_input_output2(config.universal_input_output2);
        self.set_universal_input_output3(config.universal_input_output3);
        self.set_strict_supervision(config.strict_supervision);
    }

    pub const fn architecture(&self) -> Architecture {
        match self {
            AnyMachine::Mr2a(_) => Architecture::Mr2a,
            AnyMachine::Mr2i(_) => Architecture::Mr2i,
        }
    }

    /// The 2a, if this is one.
    pub const fn as_mr2a(&self) -> Option<&Machine> {
        match self {
            AnyMachine::Mr2a(machine) => Some(machine),
            AnyMachine::Mr2i(_) => None,
        }
    }

    /// The 2a, if this is one.
    pub fn as_mr2a_mut(&mut self) -> Option<&mut Machine> {
        match self {
            AnyMachine::Mr2a(machine) => Some(machine),
            AnyMachine::Mr2i(_) => None,
        }
    }

    /// The 2i, if this is one.
    pub const fn as_mr2i(&self) -> Option<&Mr2iMachine> {
        match self {
            AnyMachine::Mr2i(machine) => Some(machine),
            AnyMachine::Mr2a(_) => None,
        }
    }

    /// The 2i, if this is one.
    pub fn as_mr2i_mut(&mut self) -> Option<&mut Mr2iMachine> {
        match self {
            AnyMachine::Mr2i(machine) => Some(machine),
            AnyMachine::Mr2a(_) => None,
        }
    }

    /// Switch the board to `architecture`, keeping the bus, the step mode,
    /// the clock frequency and the supervision setting. The CPU starts from
    /// a reset. Nothing happens if the board already runs `architecture`.
    pub fn switch_to(&mut self, architecture: Architecture) {
        if self.architecture() == architecture {
            return;
        }
        let step_mode = self.step_mode();
        let clock_frequency = self.clock_frequency();
        let strict = self.strict_supervision();
        let bus = mem::replace(self.bus_mut(), Bus::new());
        *self = match architecture {
            Architecture::Mr2a => {
                let mut machine = Machine::new(MachineConfig::default());
                *machine.raw_mut().bus_mut() = bus;
                machine.cpu_reset();
                AnyMachine::Mr2a(machine)
            }
            Architecture::Mr2i => AnyMachine::Mr2i(Mr2iMachine::with_bus(bus)),
        };
        self.set_step_mode(step_mode);
        self.set_clock_frequency(clock_frequency);
        self.set_strict_supervision(strict);
    }

    /// Load an assembled program, switching to the 2a first if needed.
    /// See [`Machine::load`].
    pub fn load_mr2a(&mut self, program: ByteCode) {
        self.switch_to(Architecture::Mr2a);
        if let AnyMachine::Mr2a(machine) = self {
            machine.load(program);
        }
    }

    /// Load a microprogram, switching to the 2i first if needed.
    /// See [`Mr2iMachine::load`].
    pub fn load_mr2i(&mut self, program: Mr2iProgram) {
        self.switch_to(Architecture::Mr2i);
        if let AnyMachine::Mr2i(machine) = self {
            machine.load(program);
        }
    }

    /// The bus, shared by both designs.
    pub fn bus(&self) -> &Bus {
        match self {
            AnyMachine::Mr2a(machine) => machine.bus(),
            AnyMachine::Mr2i(machine) => machine.bus(),
        }
    }

    /// Mutable access to the bus.
    pub fn bus_mut(&mut self) -> &mut Bus {
        match self {
            AnyMachine::Mr2a(machine) => machine.raw_mut().bus_mut(),
            AnyMachine::Mr2i(machine) => machine.bus_mut(),
        }
    }

    pub fn state(&self) -> State {
        match self {
            AnyMachine::Mr2a(machine) => machine.state(),
            AnyMachine::Mr2i(machine) => machine.state(),
        }
    }

    pub fn step_mode(&self) -> StepMode {
        match self {
            AnyMachine::Mr2a(machine) => machine.step_mode(),
            AnyMachine::Mr2i(machine) => machine.step_mode(),
        }
    }

    pub fn set_step_mode(&mut self, step_mode: StepMode) {
        match self {
            AnyMachine::Mr2a(machine) => machine.set_step_mode(step_mode),
            AnyMachine::Mr2i(machine) => machine.set_step_mode(step_mode),
        }
    }

    /// The CPU clock frequency, in Hertz.
    pub fn clock_frequency(&self) -> f64 {
        match self {
            AnyMachine::Mr2a(machine) => machine.clock_frequency(),
            AnyMachine::Mr2i(machine) => machine.clock_frequency(),
        }
    }

    /// Set the CPU clock frequency, in Hertz.
    pub fn set_clock_frequency(&mut self, clock_frequency: f64) {
        match self {
            AnyMachine::Mr2a(machine) => machine.raw_mut().set_clock_frequency(clock_frequency),
            AnyMachine::Mr2i(machine) => machine.set_clock_frequency(clock_frequency),
        }
    }

    fn strict_supervision(&self) -> bool {
        match self {
            AnyMachine::Mr2a(machine) => machine.strict_supervision(),
            AnyMachine::Mr2i(machine) => machine.strict_supervision(),
        }
    }

    /// Halt on a [`SupervisionWarning`] instead of only reporting it.
    pub fn set_strict_supervision(&mut self, strict: bool) {
        match self {
            AnyMachine::Mr2a(machine) => machine.raw_mut().set_strict_supervision(strict),
            AnyMachine::Mr2i(machine) => machine.set_strict_supervision(strict),
        }
    }

    /// The [`SupervisionWarning`]s since the last reset.
    pub fn supervision_warnings(&self) -> &[SupervisionWarning] {
        match self {
            AnyMachine::Mr2a(machine) => machine.supervision_warnings(),
            AnyMachine::Mr2i(machine) => machine.supervision_warnings(),
        }
    }

    /// Emulate one CPU clock.
    pub fn trigger_clock_edge(&mut self) {
        match self {
            AnyMachine::Mr2a(machine) => machine.raw_mut().trigger_clock_edge(),
            AnyMachine::Mr2i(machine) => machine.trigger_clock_edge(),
        }
    }

    /// Press the CLK key: one clock, or in [`StepMode::Assembly`] one
    /// instruction (2a) or microinstruction (2i).
    pub fn trigger_key_clock(&mut self) {
        match self.step_mode() {
            StepMode::Real => self.trigger_clock_edge(),
            StepMode::Assembly => {
                self.step_instruction(AnyMachine::trigger_clock_edge);
            }
        }
    }

    /// Run the rest of the current instruction, calling `clock` for every
    /// clock. `clock` must emulate exactly one clock, e.g. with
    /// [`AnyMachine::trigger_clock_edge`], and may do more around it. Returns
    /// the number of clocks.
    ///
    /// On the 2a this is an assembly instruction, see
    /// [`Machine::trigger_key_clock`]. On the 2i it is one microinstruction,
    /// see [`Mr2iMachine::trigger_key_clock`].
    pub fn step_instruction<F>(&mut self, mut clock: F) -> usize
    where
        F: FnMut(&mut AnyMachine),
    {
        let running = |machine: &AnyMachine| machine.state() == State::Running;
        let mut clocks = 0;
        match self.architecture() {
            Architecture::Mr2a => {
                // Start the next instruction ...
                while self.is_instruction_done() && running(self) {
                    clock(self);
                    clocks += 1;
                }
                // ... and finish it.
                while !self.is_instruction_done() && running(self) {
                    clock(self);
                    clocks += 1;
                }
            }
            Architecture::Mr2i => {
                let mut last = false;
                while !self.mr2i_step_over(last) {
                    last = self.is_instruction_done();
                    clock(self);
                    clocks += 1;
                }
            }
        }
        clocks
    }

    fn mr2i_step_over(&self, last: bool) -> bool {
        match self {
            AnyMachine::Mr2i(machine) => machine.is_instruction_step_over(last),
            // The clock switched the design: the step is over.
            AnyMachine::Mr2a(_) => true,
        }
    }

    /// See [`Machine::is_instruction_done`] and
    /// [`Mr2iMachine::is_instruction_done`].
    pub fn is_instruction_done(&self) -> bool {
        match self {
            AnyMachine::Mr2a(machine) => machine.is_instruction_done(),
            AnyMachine::Mr2i(machine) => machine.is_instruction_done(),
        }
    }

    /// Press the interrupt key. On the 2i this is the `continue` key of the
    /// 2i manual.
    pub fn trigger_key_interrupt(&mut self) {
        match self {
            AnyMachine::Mr2a(machine) => machine.trigger_key_interrupt(),
            AnyMachine::Mr2i(machine) => machine.trigger_key_interrupt(),
        }
    }

    /// Press the CONTINUE key. On the 2i this is the `loop` key of the 2i
    /// manual.
    pub fn trigger_key_continue(&mut self) {
        match self {
            AnyMachine::Mr2a(machine) => machine.trigger_key_continue(),
            AnyMachine::Mr2i(machine) => machine.trigger_key_continue(),
        }
    }

    /// Reset the program execution (the RESET key).
    pub fn cpu_reset(&mut self) {
        match self {
            AnyMachine::Mr2a(machine) => machine.cpu_reset(),
            AnyMachine::Mr2i(machine) => machine.cpu_reset(),
        }
    }

    /// Reset the whole board.
    pub fn master_reset(&mut self) {
        match self {
            AnyMachine::Mr2a(machine) => machine.master_reset(),
            AnyMachine::Mr2i(machine) => machine.master_reset(),
        }
    }

    pub fn set_input_fc(&mut self, number: u8) {
        self.bus_mut().input_fc(number)
    }

    pub fn set_input_fd(&mut self, number: u8) {
        self.bus_mut().input_fd(number)
    }

    pub fn set_input_fe(&mut self, number: u8) {
        self.bus_mut().input_fe(number)
    }

    pub fn set_input_ff(&mut self, number: u8) {
        self.bus_mut().input_ff(number)
    }

    /// See [`Machine::set_digital_input1`].
    pub fn set_digital_input1(&mut self, digital_input1: u8) {
        self.bus_mut()
            .board_mut()
            .set_digital_input1(digital_input1)
    }

    /// See [`Machine::set_temp`].
    pub fn set_temp(&mut self, temp: f32) {
        self.bus_mut().board_mut().set_temp(temp)
    }

    /// See [`Machine::set_jumper1`].
    pub fn set_jumper1(&mut self, jumper1: bool) {
        self.bus_mut().board_mut().set_jumper1(jumper1)
    }

    /// See [`Machine::set_jumper2`].
    pub fn set_jumper2(&mut self, jumper2: bool) {
        self.bus_mut().board_mut().set_jumper2(jumper2)
    }

    /// See [`Machine::set_analog_input1`].
    pub fn set_analog_input1(&mut self, analog_input1: f32) {
        self.bus_mut().board_mut().set_analog_input1(analog_input1)
    }

    /// See [`Machine::set_analog_input2`].
    pub fn set_analog_input2(&mut self, analog_input2: f32) {
        self.bus_mut().board_mut().set_analog_input2(analog_input2)
    }

    /// See [`Machine::set_universal_input_output1`].
    pub fn set_universal_input_output1(&mut self, uio1: bool) {
        self.bus_mut().board_mut().set_universal_input_output1(uio1)
    }

    /// See [`Machine::set_universal_input_output2`].
    pub fn set_universal_input_output2(&mut self, uio2: bool) {
        self.bus_mut().board_mut().set_universal_input_output2(uio2)
    }

    /// See [`Machine::set_universal_input_output3`].
    pub fn set_universal_input_output3(&mut self, uio3: bool) {
        self.bus_mut().board_mut().set_universal_input_output3(uio3)
    }

    /// See [`Machine::set_uio`].
    pub fn set_uio(&mut self, pin: UioPin, level: bool) {
        match pin {
            UioPin::Uio1 => self.set_universal_input_output1(level),
            UioPin::Uio2 => self.set_universal_input_output2(level),
            UioPin::Uio3 => self.set_universal_input_output3(level),
        }
    }
}

impl From<Machine> for AnyMachine {
    fn from(machine: Machine) -> Self {
        AnyMachine::Mr2a(machine)
    }
}

impl From<Mr2iMachine> for AnyMachine {
    fn from(machine: Mr2iMachine) -> Self {
        AnyMachine::Mr2i(machine)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{compiler::Translator, parser::AsmParser};

    const ANSWER: &str = "
        00000: 00 00001 | 00 | 000 0101 01 | 01 1100 | 0
        00001: 11 00010 | 00 | 000 0000 01 | 00 0100 | 0
        00010: 00 00001 | 00 | 000 0000 01 | 00 0101 | 0
        00011: 00 00100 | 00 | 000 0000 01 | 00 1000 | 0
        00100: 00 00101 | 00 | 000 0000 01 | 00 1000 | 0
        00101: 00 00110 | 00 | 001 1110 01 | 01 1100 | 0
        00110: 00 00000 | 11 | 001 0000 00 | 00 1100 | 0
    ";

    fn assembly(source: &str) -> ByteCode {
        Translator::compile(&AsmParser::parse(source).unwrap())
    }

    #[test]
    fn a_2i_step_is_one_microinstruction() {
        let mut machine = AnyMachine::new(Architecture::Mr2i, MachineConfig::default());
        machine.load_mr2i(ANSWER.parse().unwrap());
        machine.set_step_mode(StepMode::Assembly);
        // Reset and the empty word
        assert_eq!(machine.step_instruction(AnyMachine::trigger_clock_edge), 3);
        let mut addresses = vec![];
        for _ in 0..8 {
            assert_eq!(machine.step_instruction(AnyMachine::trigger_clock_edge), 1);
            addresses.push(machine.as_mr2i().unwrap().current_word().unwrap().0);
        }
        // R0 = 5; R0 = R0 + R0 (until 40); R0 = R0 + 1 (41); ...
        assert_eq!(&addresses[..3], &[1, 2, 1]);
        for _ in 0..20 {
            machine.trigger_key_clock();
        }
        assert_eq!(machine.bus().output_fe(), 42);
    }

    #[test]
    fn a_2a_step_is_one_assembly_instruction() {
        let mut machine = AnyMachine::new(Architecture::Mr2a, MachineConfig::default());
        machine.load_mr2a(assembly(
            "#! mrasm\n.ORG 0\nLOOP:\nINC R0\nST (0xFF), R0\nJR LOOP\n",
        ));
        machine.set_step_mode(StepMode::Assembly);
        for _ in 0..3 {
            machine.trigger_key_clock();
        }
        assert_eq!(machine.bus().output_ff(), 1);
    }

    #[test]
    fn switching_keeps_the_bus_and_settings() {
        let mut machine = AnyMachine::new(
            Architecture::Mr2a,
            MachineConfig {
                input_fd: 3,
                temp: 1.5,
                ..MachineConfig::default()
            },
        );
        machine.bus_mut().memory_mut()[0x10] = 99;
        machine.set_step_mode(StepMode::Assembly);
        machine.set_clock_frequency(1000.0);
        machine.load_mr2i(Mr2iProgram::looping());
        assert_eq!(machine.architecture(), Architecture::Mr2i);
        assert_eq!(machine.bus().read(0xFD), 3);
        assert_eq!(machine.bus().memory()[0x10], 99);
        assert_eq!(machine.step_mode(), StepMode::Assembly);
        assert_eq!(machine.clock_frequency(), 1000.0);
        machine.load_mr2a(assembly("#! mrasm\n.ORG 0\nLOOP:\nJR LOOP\n"));
        assert_eq!(machine.architecture(), Architecture::Mr2a);
        assert_eq!(machine.bus().read(0xFD), 3);
        assert_eq!(machine.clock_frequency(), 1000.0);
    }

    #[test]
    fn the_2i_drives_the_mr2da2() {
        let program: Mr2iProgram = "
            # R0 = F8; R0 = R0 + F8 (F0); R1 = 5; (R0) = R1
            00000: 00 00001 | 00 | 000 1000 01 | 01 1100 | 0
            00001: 00 00010 | 00 | 000 1000 01 | 01 0100 | 0
            00010: 00 00011 | 00 | 001 0101 01 | 01 1100 | 0
            00011: 00 00011 | 11 | 000 0001 00 | 00 1100 | 0
        "
        .parse()
        .unwrap();
        let mut machine = AnyMachine::new(Architecture::Mr2i, MachineConfig::default());
        machine.load_mr2i(program);
        machine.set_step_mode(StepMode::Assembly);
        for _ in 0..5 {
            machine.trigger_key_clock();
        }
        assert_eq!(machine.as_mr2i().unwrap().registers()[0], 0xF0);
        // The digital output P-DO1 of the MR2DA2, and DAC1 behind it
        assert_eq!(*machine.bus().board().digital_output1(), 5);
        assert!(machine.bus().board().analog_outputs()[0] > 0.0);
    }
}
