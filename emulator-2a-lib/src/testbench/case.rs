//! A single test case: one program, one set of inputs, one run, one verdict.
//!
//! # Naming
//!
//! Every method on [`TestCase`] falls into one of three families, and the name
//! says which:
//!
//! | Shape | Means | Example |
//! |---|---|---|
//! | bare name | an initial value, set before the first clock edge | `.input_fc(3)` |
//! | `_at` suffix | a stimulus, applied before a chosen cycle | `.input_fc_at(5_000, 7)` |
//! | `expect_` prefix | an expectation, checked after the run | `.expect_output_ff(42)` |

use std::borrow::Cow;

use crate::machine::{
    InputRegister, Machine, MachineConfig, RegisterNumber, SquareWave, State, StepMode, UioPin,
    DAICR, DAISR, DASR, DEFAULT_CLOCK_FREQUENCY, MISR,
};

use super::{
    engine,
    probe::{Assertion, Matcher, Probe, Value},
    program::{Program, ProgramError},
    report::CaseReport,
    stimulus::{Drive, Schedule, ScheduledStimulus, Stimulus},
    stop::StopCondition,
    RunOutcome,
};

/// One test case.
///
/// Built by chaining; run with [`run`](TestCase::run).
///
/// ```
/// # use emulator_2a_lib::testbench::TestCase;
/// let report = TestCase::new("increments once")
///     .program(r#"#! mrasm
///         INC R0
///         ST (0xFF), R0
///         STOP
///     "#)
///     .max_cycles(1_000)
///     .expect_stopped()
///     .expect_output_ff(1)
///     .run();
///
/// assert!(report.passed(), "{}", report);
/// ```
#[derive(Clone)]
pub struct TestCase {
    pub(crate) name: String,
    pub(crate) program: Option<Program>,
    pub(crate) machine_config: MachineConfig,
    pub(crate) step_mode: Option<StepMode>,
    pub(crate) clock_frequency: Option<f64>,
    pub(crate) stimuli: Vec<ScheduledStimulus>,
    pub(crate) drives: Vec<Drive>,
    pub(crate) max_cycles: Option<usize>,
    pub(crate) on_halt: bool,
    #[allow(clippy::type_complexity)]
    pub(crate) stop_predicate: Option<(
        Cow<'static, str>,
        std::sync::Arc<dyn Fn(&Machine, usize) -> bool + Send + Sync>,
    )>,
    pub(crate) assertions: Vec<Assertion>,
}

impl std::fmt::Debug for TestCase {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TestCase")
            .field("name", &self.name)
            .field("program", &self.program.as_ref().map(Program::label))
            .field("machine_config", &self.machine_config)
            .field("step_mode", &self.step_mode)
            .field("clock_frequency", &self.clock_frequency)
            .field("stimuli", &self.stimuli)
            .field("drives", &self.drives)
            .field("max_cycles", &self.max_cycles)
            .field("on_halt", &self.on_halt)
            .field(
                "stop_predicate",
                &self.stop_predicate.as_ref().map(|(label, _)| label),
            )
            .field("assertions", &self.assertions)
            .finish()
    }
}

/// A [`TestCase`] with every bench-level default filled in, ready to run.
#[derive(Debug)]
pub(crate) struct ResolvedCase {
    pub program: Program,
    pub machine_config: MachineConfig,
    pub step_mode: StepMode,
    pub clock_frequency: f64,
    pub stimuli: Vec<ScheduledStimulus>,
    pub drives: Vec<Drive>,
    pub stop: StopCondition,
}

impl TestCase {
    /// A new case with the given name.
    ///
    /// The name is what identifies the case in a report, so make it say what
    /// the case is about.
    pub fn new(name: impl Into<String>) -> Self {
        TestCase {
            name: name.into(),
            program: None,
            machine_config: MachineConfig::default(),
            step_mode: None,
            clock_frequency: None,
            stimuli: Vec::new(),
            drives: Vec::new(),
            max_cycles: None,
            on_halt: true,
            stop_predicate: None,
            assertions: Vec::new(),
        }
    }

    /// This case's name.
    pub fn name(&self) -> &str {
        &self.name
    }

    // -- program and machine --------------------------------------------------

    /// The program to run.
    ///
    /// Accepts source text, a [`Program`], a path or already-compiled
    /// [`ByteCode`](crate::compiler::ByteCode). A case in a
    /// [`TestBench`](super::TestBench) inherits the bench's program if it does
    /// not set one.
    pub fn program(mut self, program: impl Into<Program>) -> Self {
        self.program = Some(program.into());
        self
    }

    /// The machine's starting configuration, all at once.
    ///
    /// Replaces anything the individual input setters have set so far.
    pub fn machine_config(mut self, config: MachineConfig) -> Self {
        self.machine_config = config;
        self
    }

    /// Execute one assembly instruction per cycle instead of one microword.
    ///
    /// **This redefines "cycle"** for the cycle budget, for stimulus schedules
    /// and for [`expect_cycles`](TestCase::expect_cycles). Use the default,
    /// [`StepMode::Real`], for anything to do with timing.
    pub fn step_mode(mut self, mode: StepMode) -> Self {
        self.step_mode = Some(mode);
        self
    }

    /// The clock frequency, in Hertz, used to convert
    /// [`square_wave_hz`](TestCase::square_wave_hz) into cycles, and to relate
    /// the CPU clock to the interrupt timer's own clock (see
    /// [`RawMachine::set_clock_frequency`](crate::machine::RawMachine::set_clock_frequency)).
    ///
    /// Defaults to [`DEFAULT_CLOCK_FREQUENCY`]. It changes nothing about what
    /// the machine does — the emulator is driven by cycles, not by time.
    pub fn clock(mut self, hertz: f64) -> Self {
        self.clock_frequency = Some(hertz);
        self
    }

    // -- initial inputs -------------------------------------------------------

    /// Set input register `FC` before the run.
    pub fn input_fc(mut self, byte: u8) -> Self {
        self.machine_config.input_fc = byte;
        self
    }

    /// Set input register `FD` before the run.
    pub fn input_fd(mut self, byte: u8) -> Self {
        self.machine_config.input_fd = byte;
        self
    }

    /// Set input register `FE` before the run.
    pub fn input_fe(mut self, byte: u8) -> Self {
        self.machine_config.input_fe = byte;
        self
    }

    /// Set input register `FF` before the run.
    pub fn input_ff(mut self, byte: u8) -> Self {
        self.machine_config.input_ff = byte;
        self
    }

    /// Set all four input registers before the run.
    pub fn inputs(self, fc: u8, fd: u8, fe: u8, ff: u8) -> Self {
        self.input_fc(fc).input_fd(fd).input_fe(fe).input_ff(ff)
    }

    /// Set the input register named by `register` before the run.
    ///
    /// The general form of [`input_fc`](TestCase::input_fc) and friends, for
    /// when the register is chosen at run time.
    pub fn input(self, register: InputRegister, byte: u8) -> Self {
        match register {
            InputRegister::Fc => self.input_fc(byte),
            InputRegister::Fd => self.input_fd(byte),
            InputRegister::Fe => self.input_fe(byte),
            InputRegister::Ff => self.input_ff(byte),
        }
    }

    /// Fill consecutive input registers, starting at `first`.
    ///
    /// This is the primitive for a program that takes an argument wider than a
    /// byte: say where it starts and hand over the bytes, lowest address first.
    /// Byte order is yours to choose, because the machine has no opinion —
    /// `&value.to_le_bytes()` and `&value.to_be_bytes()` both work.
    ///
    /// ```
    /// # use emulator_2a_lib::{machine::InputRegister, testbench::TestCase};
    /// # let case =
    /// TestCase::new("two 16-bit arguments")
    ///     .program("#! mrasm\n    STOP\n")
    ///     // one argument in FC/FD, another in FE/FF
    ///     .input_bytes(InputRegister::Fc, &0x1234u16.to_le_bytes())
    ///     .input_bytes(InputRegister::Fe, &0xABCDu16.to_le_bytes());
    /// ```
    ///
    /// # Panics
    ///
    /// If `bytes` does not fit between `first` and `FF`. There are only four
    /// input registers, so asking to write past the end is a mistake in the
    /// test rather than something a program could cause.
    pub fn input_bytes(mut self, first: InputRegister, bytes: &[u8]) -> Self {
        assert!(
            bytes.len() <= first.remaining(),
            "cannot write {} bytes starting at {first}: only {} input register(s) \
             remain up to FF",
            bytes.len(),
            first.remaining()
        );
        let mut register = Some(first);
        for byte in bytes {
            let at = register.expect("length was checked above");
            self = self.input(at, *byte);
            register = at.next();
        }
        self
    }

    /// Set a 16-bit value across two consecutive input registers.
    ///
    /// The low byte goes in `low` and the high byte in the register above it,
    /// which is what the 2a's own routines expect. For the other byte order use
    /// [`input_bytes`](TestCase::input_bytes) with `to_be_bytes`.
    ///
    /// ```
    /// # use emulator_2a_lib::{machine::InputRegister, testbench::TestCase};
    /// # let case =
    /// TestCase::new("a 16-bit argument in FC/FD")
    ///     .program("#! mrasm\n    STOP\n")
    ///     .input_u16_from(InputRegister::Fc, 0x1234);   // FC = 0x34, FD = 0x12
    /// ```
    ///
    /// # Panics
    ///
    /// If `low` is `FF`, which leaves nowhere for the high byte.
    pub fn input_u16_from(self, low: InputRegister, value: u16) -> Self {
        self.input_bytes(low, &value.to_le_bytes())
    }

    /// Set a 16-bit value in `FE` and `FF`, low byte in `FE`.
    ///
    /// The common case, and the layout `expect_output_u16` reads back. Use
    /// [`input_u16_from`](TestCase::input_u16_from) to put the value somewhere
    /// else — a program taking two 16-bit arguments wants one in `FC`/`FD`.
    pub fn input_u16(self, value: u16) -> Self {
        self.input_u16_from(InputRegister::Fe, value)
    }

    /// Set the digital input P-DI1 on the MR2DA2 before the run.
    pub fn digital_input1(mut self, byte: u8) -> Self {
        self.machine_config.digital_input1 = byte;
        self
    }

    /// Set the voltage at analog input P-AI1 before the run.
    pub fn analog_input1(mut self, volts: f32) -> Self {
        self.machine_config.analog_input1 = volts;
        self
    }

    /// Set the voltage at analog input P-AI2 before the run.
    pub fn analog_input2(mut self, volts: f32) -> Self {
        self.machine_config.analog_input2 = volts;
        self
    }

    /// Set the temperature sensor's output voltage before the run.
    ///
    /// The sensor feeds the same comparator as P-AI2.
    pub fn temp(mut self, volts: f32) -> Self {
        self.machine_config.temp = volts;
        self
    }

    /// Plug or unplug jumper J1 before the run.
    pub fn jumper1(mut self, plugged: bool) -> Self {
        self.machine_config.jumper1 = plugged;
        self
    }

    /// Plug or unplug jumper J2 before the run.
    pub fn jumper2(mut self, plugged: bool) -> Self {
        self.machine_config.jumper2 = plugged;
        self
    }

    /// Set a universal I/O pin before the run.
    ///
    /// This does not configure the pin as an input; the program has to do that.
    pub fn uio(mut self, pin: UioPin, level: bool) -> Self {
        match pin {
            UioPin::Uio1 => self.machine_config.universal_input_output1 = level,
            UioPin::Uio2 => self.machine_config.universal_input_output2 = level,
            UioPin::Uio3 => self.machine_config.universal_input_output3 = level,
        }
        self
    }

    // -- timed stimuli --------------------------------------------------------

    /// Apply a stimulus before the given cycle.
    pub fn at(self, cycle: usize, stimulus: Stimulus) -> Self {
        self.on(Schedule::at(cycle), stimulus)
    }

    /// Apply a stimulus on a schedule.
    pub fn on(mut self, schedule: Schedule, stimulus: Stimulus) -> Self {
        self.stimuli.push(ScheduledStimulus { schedule, stimulus });
        self
    }

    /// Set input register `FC` before the given cycle.
    pub fn input_fc_at(self, cycle: usize, byte: u8) -> Self {
        self.at(cycle, Stimulus::InputFc(byte))
    }

    /// Set input register `FD` before the given cycle.
    pub fn input_fd_at(self, cycle: usize, byte: u8) -> Self {
        self.at(cycle, Stimulus::InputFd(byte))
    }

    /// Set input register `FE` before the given cycle.
    pub fn input_fe_at(self, cycle: usize, byte: u8) -> Self {
        self.at(cycle, Stimulus::InputFe(byte))
    }

    /// Set input register `FF` before the given cycle.
    pub fn input_ff_at(self, cycle: usize, byte: u8) -> Self {
        self.at(cycle, Stimulus::InputFf(byte))
    }

    /// Set the input register named by `register` before the given cycle.
    pub fn input_at(self, cycle: usize, register: InputRegister, byte: u8) -> Self {
        match register {
            InputRegister::Fc => self.input_fc_at(cycle, byte),
            InputRegister::Fd => self.input_fd_at(cycle, byte),
            InputRegister::Fe => self.input_fe_at(cycle, byte),
            InputRegister::Ff => self.input_ff_at(cycle, byte),
        }
    }

    /// Set the digital input P-DI1 before the given cycle.
    pub fn digital_input1_at(self, cycle: usize, byte: u8) -> Self {
        self.at(cycle, Stimulus::DigitalInput1(byte))
    }

    /// Set the voltage at P-AI1 before the given cycle.
    pub fn analog_input1_at(self, cycle: usize, volts: f32) -> Self {
        self.at(cycle, Stimulus::AnalogInput1(volts))
    }

    /// Set the voltage at P-AI2 before the given cycle.
    pub fn analog_input2_at(self, cycle: usize, volts: f32) -> Self {
        self.at(cycle, Stimulus::AnalogInput2(volts))
    }

    /// Set the temperature sensor's voltage before the given cycle.
    pub fn temp_at(self, cycle: usize, volts: f32) -> Self {
        self.at(cycle, Stimulus::Temp(volts))
    }

    /// Plug or unplug jumper J1 before the given cycle.
    pub fn jumper1_at(self, cycle: usize, plugged: bool) -> Self {
        self.at(cycle, Stimulus::Jumper1(plugged))
    }

    /// Plug or unplug jumper J2 before the given cycle.
    pub fn jumper2_at(self, cycle: usize, plugged: bool) -> Self {
        self.at(cycle, Stimulus::Jumper2(plugged))
    }

    /// Set a universal I/O pin before the given cycle.
    pub fn uio_at(self, cycle: usize, pin: UioPin, level: bool) -> Self {
        self.at(cycle, Stimulus::Uio(pin, level))
    }

    /// Press the INTERRUPT key before the given cycle.
    ///
    /// The interrupt only reaches the program if it has enabled the key
    /// interrupt in the MICR.
    pub fn key_interrupt_at(self, cycle: usize) -> Self {
        self.at(cycle, Stimulus::KeyInterrupt)
    }

    /// Press the INTERRUPT key every `period` cycles.
    pub fn key_interrupts_every(self, period: usize) -> Self {
        self.on(Schedule::every(period), Stimulus::KeyInterrupt)
    }

    /// Reset the CPU before the given cycle.
    ///
    /// Registers and program flow are reset; RAM, the input registers and the
    /// board are not.
    pub fn cpu_reset_at(self, cycle: usize) -> Self {
        self.at(cycle, Stimulus::CpuReset)
    }

    /// Reset the whole machine before the given cycle.
    ///
    /// Also clears the input registers, the timer and the board — but not RAM.
    pub fn master_reset_at(self, cycle: usize) -> Self {
        self.at(cycle, Stimulus::MasterReset)
    }

    /// Press the CONTINUE key before the given cycle.
    ///
    /// Only useful together with
    /// [`keep_running_when_halted`](TestCase::keep_running_when_halted); by
    /// default a run ends the moment the machine halts, so there is nothing
    /// left to continue.
    pub fn key_continue_at(self, cycle: usize) -> Self {
        self.at(cycle, Stimulus::KeyContinue)
    }

    // -- continuous drives ----------------------------------------------------

    /// Drive a square wave onto a universal I/O pin for the whole run.
    ///
    /// `half_period_cycles` is how long the pin is held at each level, so a
    /// full period is twice that. The wave starts low, so the first edge the
    /// program sees is a rising one.
    pub fn square_wave(self, pin: UioPin, half_period_cycles: usize) -> Self {
        self.drive(pin, SquareWave::new(half_period_cycles))
    }

    /// Drive a square wave of the given frequency onto a universal I/O pin.
    ///
    /// The frequency is converted to cycles using this case's
    /// [`clock`](TestCase::clock). A frequency the machine cannot carry drives
    /// no wave at all.
    pub fn square_wave_hz(self, pin: UioPin, frequency: f64) -> Self {
        let clock = self.clock_frequency.unwrap_or(DEFAULT_CLOCK_FREQUENCY);
        match SquareWave::for_frequency(clock, frequency) {
            Some(wave) => self.drive(pin, wave),
            None => self,
        }
    }

    /// Drive a fully specified wave onto a universal I/O pin.
    pub fn drive(mut self, pin: UioPin, wave: SquareWave) -> Self {
        self.drives.push(Drive { pin, wave });
        self
    }

    // -- stopping -------------------------------------------------------------

    /// The most cycles to emulate.
    ///
    /// Defaults to [`DEFAULT_MAX_CYCLES`](super::DEFAULT_MAX_CYCLES). A case in
    /// a [`TestBench`](super::TestBench) inherits the bench's budget if it does
    /// not set one.
    pub fn max_cycles(mut self, cycles: usize) -> Self {
        self.max_cycles = Some(cycles);
        self
    }

    /// Keep clocking after the machine halts, instead of ending the run.
    ///
    /// Pair it with [`key_continue_at`](TestCase::key_continue_at) to test what
    /// a program does after a `STOP`.
    pub fn keep_running_when_halted(mut self) -> Self {
        self.on_halt = false;
        self
    }

    /// Also end the run when `predicate` says so.
    ///
    /// It is checked after every clock edge, and receives the machine and the
    /// number of cycles emulated so far.
    pub fn stop_when(
        mut self,
        label: impl Into<Cow<'static, str>>,
        predicate: impl Fn(&Machine, usize) -> bool + Send + Sync + 'static,
    ) -> Self {
        self.stop_predicate = Some((label.into(), std::sync::Arc::new(predicate)));
        self
    }

    // -- assertions -----------------------------------------------------------

    /// Read `probe` after the run and compare it with `matcher`.
    ///
    /// The general form. Every `expect_*` method below is a shorthand for it.
    pub fn expect(mut self, probe: Probe, matcher: Matcher) -> Self {
        self.assertions.push(Assertion::check(probe, matcher));
        self
    }

    /// Add a fully built assertion.
    pub fn assert(mut self, assertion: Assertion) -> Self {
        self.assertions.push(assertion);
        self
    }

    /// Expect the machine to end in this state.
    pub fn expect_state(self, state: State) -> Self {
        self.expect(Probe::State, Matcher::Equals(Value::State(state)))
    }

    /// Expect the machine to still be running, i.e. not to have halted.
    pub fn expect_running(self) -> Self {
        self.expect_state(State::Running)
    }

    /// Expect the machine to have halted by executing `STOP`.
    pub fn expect_stopped(self) -> Self {
        self.expect_state(State::Stopped)
    }

    /// Expect the machine to have halted because of an error.
    ///
    /// A stack overflow, a jump past the end of the program, or executing the
    /// `0x00` opcode.
    pub fn expect_error_stopped(self) -> Self {
        self.expect_state(State::ErrorStopped)
    }

    /// Expect the machine to have halted, either way.
    pub fn expect_halted(self) -> Self {
        self.expect(
            Probe::State,
            Matcher::OneOf(vec![
                Value::State(State::Stopped),
                Value::State(State::ErrorStopped),
            ]),
        )
    }

    /// Expect this byte in output register `FE`.
    pub fn expect_output_fe(self, byte: u8) -> Self {
        self.expect(Probe::OutputFe, Matcher::Equals(Value::Byte(byte)))
    }

    /// Expect this byte in output register `FF`.
    pub fn expect_output_ff(self, byte: u8) -> Self {
        self.expect(Probe::OutputFf, Matcher::Equals(Value::Byte(byte)))
    }

    /// Expect these bytes in the two output registers.
    pub fn expect_output(self, fe: u8, ff: u8) -> Self {
        self.expect_output_fe(fe).expect_output_ff(ff)
    }

    /// Expect this 16-bit value across the two output registers, `FE` low and `FF` high.
    pub fn expect_output_u16(self, value: u16) -> Self {
        self.expect_output(value as u8, (value >> 8) as u8)
    }

    /// Expect this byte in the given register.
    pub fn expect_register(self, register: RegisterNumber, byte: u8) -> Self {
        self.expect(
            Probe::Register(register),
            Matcher::Equals(Value::Byte(byte)),
        )
    }

    /// Expect this value in the program counter, `R3`.
    pub fn expect_pc(self, address: u8) -> Self {
        self.expect_register(RegisterNumber::R3, address)
    }

    /// Expect this value in the stack pointer, `R5`.
    pub fn expect_stack_pointer(self, address: u8) -> Self {
        self.expect(Probe::StackPointer, Matcher::Equals(Value::Byte(address)))
    }

    /// Expect the carry flag to be set or clear.
    pub fn expect_carry(self, set: bool) -> Self {
        self.expect_flag(0b0001, set)
    }

    /// Expect the zero flag to be set or clear.
    pub fn expect_zero(self, set: bool) -> Self {
        self.expect_flag(0b0010, set)
    }

    /// Expect the negative flag to be set or clear.
    pub fn expect_negative(self, set: bool) -> Self {
        self.expect_flag(0b0100, set)
    }

    /// Expect interrupts to be enabled or disabled.
    pub fn expect_interrupts_enabled(self, set: bool) -> Self {
        self.expect_flag(0b1000, set)
    }

    fn expect_flag(self, mask: u8, set: bool) -> Self {
        let matcher = if set {
            Matcher::BitsSet(mask)
        } else {
            Matcher::BitsClear(mask)
        };
        self.expect(Probe::Flags, matcher)
    }

    /// Expect exactly these flags, and no others.
    pub fn expect_flags(self, flags: crate::machine::Flags) -> Self {
        self.expect(Probe::Flags, Matcher::Equals(Value::Bits(flags.bits())))
    }

    /// Expect this byte at this memory address.
    pub fn expect_memory(self, address: u8, byte: u8) -> Self {
        self.expect(Probe::Memory(address), Matcher::Equals(Value::Byte(byte)))
    }

    /// Expect this run of bytes in memory, starting at `start`.
    pub fn expect_memory_range(self, start: u8, bytes: &[u8]) -> Self {
        self.expect(
            Probe::MemoryRange {
                start,
                len: bytes.len(),
            },
            Matcher::Equals(Value::Bytes(bytes.to_vec())),
        )
    }

    /// Expect the stack to have grown exactly this far below `base_sp`.
    ///
    /// `base_sp` is the value the program loaded with `LDSP`, usually `0xEF`.
    /// A depth of `0` means the stack is balanced.
    pub fn expect_stack_depth(self, base_sp: u8, depth: usize) -> Self {
        self.expect(
            Probe::StackDepth { base: base_sp },
            Matcher::Equals(Value::Count(depth)),
        )
    }

    /// Expect the run to have taken exactly this many cycles.
    ///
    /// Exact cycle counts are brittle: every bus access below `0xF0` costs an
    /// extra wait cycle, so a small edit to a program moves the number. Prefer
    /// [`expect_cycles_at_most`](TestCase::expect_cycles_at_most).
    pub fn expect_cycles(self, cycles: usize) -> Self {
        self.expect(Probe::Cycles, Matcher::Equals(Value::Count(cycles)))
    }

    /// Expect the run to have taken no more than this many cycles.
    pub fn expect_cycles_at_most(self, cycles: usize) -> Self {
        self.expect(Probe::Cycles, Matcher::AtMost(Value::Count(cycles)))
    }

    /// Expect the run to have taken at least this many cycles.
    pub fn expect_cycles_at_least(self, cycles: usize) -> Self {
        self.expect(Probe::Cycles, Matcher::AtLeast(Value::Count(cycles)))
    }

    /// Expect the cycle count to fall in this range, inclusive.
    pub fn expect_cycles_between(self, low: usize, high: usize) -> Self {
        self.expect(
            Probe::Cycles,
            Matcher::Between {
                low: Value::Count(low),
                high: Value::Count(high),
            },
        )
    }

    /// Expect this DAC value at analog output AO1.
    pub fn expect_digital_output1(self, byte: u8) -> Self {
        self.expect(Probe::DigitalOutput1, Matcher::Equals(Value::Byte(byte)))
    }

    /// Expect this DAC value at analog output AO2.
    pub fn expect_digital_output2(self, byte: u8) -> Self {
        self.expect(Probe::DigitalOutput2, Matcher::Equals(Value::Byte(byte)))
    }

    /// Expect this voltage, give or take `tolerance`, at analog output AO1.
    pub fn expect_analog_output1_within(self, volts: f32, tolerance: f32) -> Self {
        self.expect(
            Probe::AnalogOutput1,
            Matcher::Approx {
                target: volts,
                tolerance,
            },
        )
    }

    /// Expect this voltage, give or take `tolerance`, at analog output AO2.
    pub fn expect_analog_output2_within(self, volts: f32, tolerance: f32) -> Self {
        self.expect(
            Probe::AnalogOutput2,
            Matcher::Approx {
                target: volts,
                tolerance,
            },
        )
    }

    /// Expect these bits to be set in the board status register.
    pub fn expect_dasr_set(self, bits: DASR) -> Self {
        self.expect(Probe::Dasr, Matcher::BitsSet(bits.bits()))
    }

    /// Expect these bits to be clear in the board status register.
    pub fn expect_dasr_clear(self, bits: DASR) -> Self {
        self.expect(Probe::Dasr, Matcher::BitsClear(bits.bits()))
    }

    /// Expect these bits to be set in the board interrupt status register.
    pub fn expect_daisr_set(self, bits: DAISR) -> Self {
        self.expect(Probe::Daisr, Matcher::BitsSet(bits.bits()))
    }

    /// Expect these bits to be set in the board interrupt control register.
    pub fn expect_daicr_set(self, bits: DAICR) -> Self {
        self.expect(Probe::Daicr, Matcher::BitsSet(bits.bits()))
    }

    /// Expect these bits to be set in the minibus interrupt status register.
    pub fn expect_misr_set(self, bits: MISR) -> Self {
        self.expect(Probe::Misr, Matcher::BitsSet(bits.bits()))
    }

    /// Expect these bits to be clear in the minibus interrupt status register.
    pub fn expect_misr_clear(self, bits: MISR) -> Self {
        self.expect(Probe::Misr, Matcher::BitsClear(bits.bits()))
    }

    /// Expect a universal I/O pin to end at this level.
    pub fn expect_uio(self, pin: UioPin, level: bool) -> Self {
        self.expect(Probe::UioLevel(pin), Matcher::Equals(Value::Bool(level)))
    }

    /// Expect the program to have configured this pin as an output.
    pub fn expect_uio_is_output(self, pin: UioPin, is_output: bool) -> Self {
        self.expect(
            Probe::UioIsOutput(pin),
            Matcher::Equals(Value::Bool(is_output)),
        )
    }

    /// Expect the fan speed to fall in this range, inclusive.
    pub fn expect_fan_rpm_between(self, low: usize, high: usize) -> Self {
        self.expect(
            Probe::FanRpm,
            Matcher::Between {
                low: Value::Count(low),
                high: Value::Count(high),
            },
        )
    }

    /// Expect this byte at this bus address.
    ///
    /// The escape hatch for observables with no expectation of their own.
    pub fn expect_bus(self, address: u8, byte: u8) -> Self {
        self.expect(Probe::Bus(address), Matcher::Equals(Value::Byte(byte)))
    }

    /// Expect `check` to hold for the finished machine.
    pub fn expect_that(
        self,
        label: impl Into<Cow<'static, str>>,
        check: impl Fn(&Machine) -> bool + Send + Sync + 'static,
    ) -> Self {
        let label = label.into();
        let message = label.clone();
        self.assert(Assertion::custom(label, move |outcome| {
            if check(&outcome.machine) {
                Ok(())
            } else {
                Err(format!("`{message}` does not hold"))
            }
        }))
    }

    /// Expect `check` to hold for the whole run outcome.
    ///
    /// The closure returns `Err` with the message to show on failure, so it can
    /// explain what it actually saw.
    pub fn expect_with(
        self,
        label: impl Into<Cow<'static, str>>,
        check: impl Fn(&RunOutcome) -> Result<(), String> + Send + Sync + 'static,
    ) -> Self {
        self.assert(Assertion::custom(label, check))
    }

    // -- execution ------------------------------------------------------------

    /// Run this case and check every expectation.
    ///
    /// Never panics and never returns an error: a program that will not compile
    /// is a failing case, reported like any other.
    pub fn run(&self) -> CaseReport {
        super::report::run_case(self, None)
    }

    /// Run this case without checking anything.
    ///
    /// For measurements — how many cycles a routine takes, what a program does
    /// with a given input — where there is no expectation to state yet.
    pub fn execute(&self) -> Result<RunOutcome, std::sync::Arc<ProgramError>> {
        engine::execute(&self.resolve(None)?)
    }

    /// Fill in every default, from the bench where there is one.
    pub(crate) fn resolve(
        &self,
        defaults: Option<&super::bench::Defaults>,
    ) -> Result<ResolvedCase, std::sync::Arc<ProgramError>> {
        let program = self
            .program
            .clone()
            .or_else(|| defaults.and_then(|d| d.program.clone()))
            .ok_or_else(|| {
                std::sync::Arc::new(ProgramError::CompilerPanic {
                    message: "no program was given for this case or its test bench".to_string(),
                })
            })?;

        // A case that names no inputs of its own inherits the bench's.
        let machine_config = if self.machine_config == MachineConfig::default() {
            defaults
                .and_then(|d| d.machine_config.clone())
                .unwrap_or_default()
        } else {
            self.machine_config.clone()
        };

        let mut stop = StopCondition::new(
            self.max_cycles
                .or_else(|| defaults.and_then(|d| d.max_cycles))
                .unwrap_or(super::DEFAULT_MAX_CYCLES),
        );
        stop.on_halt = self.on_halt;
        if let Some((label, predicate)) = &self.stop_predicate {
            let predicate = std::sync::Arc::clone(predicate);
            stop.stop_when(label.clone(), move |machine, cycles| {
                predicate(machine, cycles)
            });
        }

        Ok(ResolvedCase {
            program,
            machine_config,
            step_mode: self
                .step_mode
                .or_else(|| defaults.and_then(|d| d.step_mode))
                .unwrap_or(StepMode::Real),
            clock_frequency: self.clock_frequency.unwrap_or(DEFAULT_CLOCK_FREQUENCY),
            stimuli: self.stimuli.clone(),
            drives: self.drives.clone(),
            stop,
        })
    }
}
