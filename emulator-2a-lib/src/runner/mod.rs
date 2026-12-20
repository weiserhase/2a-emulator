use derive_builder::Builder;
use thiserror::Error;

use std::{marker::PhantomData, time::Duration};

use crate::{
    compiler::{AssemblerWarning, ByteCode, Translator},
    machine::{Machine, MachineConfig, State, UioPin},
    parser::{AsmParser, ParserError},
    testbench::{Program, TestCase},
};

#[derive(Debug, Builder, Clone, PartialEq)]
#[builder(setter(prefix = "with"))]
pub struct RunnerConfig<'a> {
    /// Maximum number of cycles to emulate.
    pub max_cycles: usize,
    /// Configuration for the machine.
    /// The machine will be initialized with this configuration.
    #[builder(default)]
    pub machine_config: MachineConfig,
    /// Program to run on the machine.
    pub program: &'a str,
    /// A list of cycles at which to trigger a key edge interrupt.
    #[builder(default, setter(into))]
    pub interrupts: Vec<usize>,
    /// A list of cycles at which to trigger a cpu reset.
    #[builder(default, setter(into))]
    pub resets: Vec<usize>,
    /// Square waves to drive onto the universal I/O pins UIO1, UIO2 and UIO3.
    #[builder(default, setter(into))]
    pub uio_squares: [Option<usize>; 3],
    /// The CPU clock frequency, in Hertz. Defaults to
    /// [`DEFAULT_CLOCK_FREQUENCY`](crate::machine::DEFAULT_CLOCK_FREQUENCY).
    /// See [`TestCase::clock`].
    #[builder(default, setter(strip_option))]
    pub clock_frequency: Option<f64>,
    /// Prevent the manual creation of this struct for the purpose of extension
    #[builder(setter(skip), default)]
    _phantom: PhantomData<u8>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RunResults<'a> {
    /// Machine in the state after the last cycle.
    pub machine: Machine,
    /// Number of cycles that were emulated.
    /// This might differ from the maximum
    /// number of cycles if the machine halted.
    pub emulated_cycles: usize,
    /// The time the emulation took.
    pub time_taken: Duration,
    /// Reference to the configuration that was used to
    /// generate this result.
    pub config: &'a RunnerConfig<'a>,
    /// Problems the program assembled despite.
    ///
    /// Problems found while running are in
    /// [`RawMachine::supervision_warnings`](crate::machine::RawMachine::supervision_warnings)
    /// of [`RunResults::machine`].
    pub assembler_warnings: Vec<AssemblerWarning>,
    /// Prevent the manual creation of this struct for the purpose of extension
    _phantom: PhantomData<u8>,
}

#[derive(Debug, Error)]
pub enum VerificationError {
    #[error("State == {found:?} != {expected:?}")]
    StateMismatch { expected: State, found: State },
    #[error("Output Register FE == {found} != {expected}")]
    OutputFeMismatch { expected: u8, found: u8 },
    #[error("Output Register FF == {found} != {expected}")]
    OutputFfMismatch { expected: u8, found: u8 },
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Builder)]
#[builder(setter(prefix = "expect", strip_option), default)]
pub struct RunExpectations {
    /// The state that the program should have after execution.
    state: Option<State>,
    /// Expected output register FE
    output_fe: Option<u8>,
    /// Expected output register FF
    output_ff: Option<u8>,
}

impl<'a> RunnerConfig<'a> {
    /// The equivalent [`TestCase`] for this configuration.
    ///
    /// The runner's stimuli are a subset of what a test case can express, so
    /// the run loop itself lives in one place — see
    /// [`testbench`](crate::testbench) — and this only translates.
    fn as_test_case(&self, bytecode: ByteCode) -> TestCase {
        let mut case = TestCase::new("runner")
            .program(Program::bytecode(bytecode))
            .machine_config(self.machine_config.clone())
            .max_cycles(self.max_cycles);
        if let Some(clock) = self.clock_frequency {
            case = case.clock(clock);
        }
        // Interrupts before resets before waves, the order this has always had.
        for cycle in &self.interrupts {
            case = case.key_interrupt_at(*cycle);
        }
        for cycle in &self.resets {
            case = case.cpu_reset_at(*cycle);
        }
        for (index, half_period) in self.uio_squares.iter().enumerate() {
            let half_period = match half_period {
                Some(half_period) if *half_period > 0 => *half_period,
                _ => continue,
            };
            let pin = UioPin::from_index(index).expect("there are only three UIO pins");
            // A `SquareWave` starts low, so the first edge a program sees is a
            // rising one — the behaviour this has always had.
            case = case.square_wave(pin, half_period);
        }
        case
    }

    pub fn run(&self) -> Result<RunResults, ParserError> {
        // Compiled here rather than through `Program::source`, without a
        // `catch_unwind`, so that a program which makes the compiler abort
        // still aborts exactly as it did before the testbench existed. Only
        // the testbench catches; this path deliberately does not.
        let parsed = AsmParser::parse(self.program)?;
        let bytecode = Translator::compile(&parsed);
        let assembler_warnings = bytecode.warnings.clone();

        let outcome = self
            .as_test_case(bytecode)
            .execute()
            .expect("BUG: an already compiled program cannot fail to compile");

        Ok(RunResults {
            config: self,
            time_taken: outcome.duration,
            emulated_cycles: outcome.cycles,
            machine: outcome.machine,
            assembler_warnings,
            _phantom: PhantomData,
        })
    }
}

impl RunExpectations {
    /// Check these expectations against a finished run.
    ///
    /// Note this **short-circuits**: state, then FE, then FF, reporting only
    /// the first mismatch. That is long-standing behaviour the CLI depends on.
    /// A [`TestCase`] evaluates every expectation instead and reports them all,
    /// which is usually what you want when writing new tests.
    pub fn verify(&self, result: &RunResults) -> Result<(), VerificationError> {
        let machine = &result.machine;
        if let Some(expected) = self.state {
            let found = machine.state();
            if found != expected {
                return Err(VerificationError::StateMismatch { expected, found });
            }
        }
        if let Some(expected) = self.output_fe {
            let found = machine.bus().output_fe();
            if found != expected {
                return Err(VerificationError::OutputFeMismatch { expected, found });
            }
        }
        if let Some(expected) = self.output_ff {
            let found = machine.bus().output_ff();
            if found != expected {
                return Err(VerificationError::OutputFfMismatch { expected, found });
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basic_runner_functions_work() {
        let program = r#"#! mrasm
                INC R0
                MOV (0xFE), R0
            LOOP:
                JR LOOP
        "#;
        let config = RunnerConfigBuilder::default()
            .with_max_cycles(10_000)
            .with_program(program)
            .build()
            .unwrap();
        let res = config.run().expect("Parsing failed");
        let expectations = RunExpectationsBuilder::default()
            .expect_state(State::Running)
            .expect_output_fe(1)
            .build()
            .unwrap();
        expectations.verify(&res).expect("Verification failed");
    }

    #[test]
    fn runner_resets_work_correctly() {
        let program = r#"#! mrasm
            LOOP:
                INC R0
                ST (0xFF), R0
                JR LOOP
        "#;
        let config = RunnerConfigBuilder::default()
            .with_max_cycles(17) // Reset and the first write to FF
            .with_program(program)
            .build()
            .unwrap();
        let res = config.run().expect("Parsing failed");
        let expectations = RunExpectationsBuilder::default()
            .expect_state(State::Running)
            .expect_output_ff(1)
            .build()
            .unwrap();
        expectations.verify(&res).expect("Verification failed");
        let config = RunnerConfigBuilder::default()
            .with_max_cycles(34) // The second write to FF, 18 clocks later
            .with_program(program)
            .build()
            .unwrap();
        let res = config.run().expect("Parsing failed");
        let expectations = RunExpectationsBuilder::default()
            .expect_state(State::Running)
            .expect_output_ff(2)
            .build()
            .unwrap();
        expectations.verify(&res).expect("Verification failed");
        // Now for the test
        let config = RunnerConfigBuilder::default()
            .with_max_cycles(10_000) // Forever!
            .with_resets([9_966]) // But we reset the machine at the right moment
            .with_program(program)
            .build()
            .unwrap();
        let res = config.run().expect("Parsing failed");
        let expectations = RunExpectationsBuilder::default()
            .expect_state(State::Running)
            .expect_output_ff(2)
            .build()
            .unwrap();
        expectations.verify(&res).expect("Verification failed");
    }

    #[test]
    fn runner_interrupts_work_correctly() {
        let program = r#"#! mrasm
                JR MAIN         ; 4-5 cycles
                JR ISR
            MAIN:
                LDSP 0xEF       ; 5-9 cycles
                BITS (0xF9), 1  ; 10-19 cycles
                EI              ; 4 cycles (total: 26-40 cycles setup, with the reset)
            LOOP:
                INC R0          ; 3 cycles
                JR LOOP         ; 4-5 cycles
            ISR:
                ST (0xFF), R0
                STOP
        "#;
        let config = RunnerConfigBuilder::default()
            .with_max_cycles(10_000)
            .with_program(program)
            .with_interrupts([5_000])
            .build()
            .unwrap();
        let res = config.run().expect("Parsing failed");
        let expectations = RunExpectationsBuilder::default()
            .expect_state(State::Stopped)
            // 3 reset clocks, and BITS (0xF9) makes two I/O accesses with a
            // wait state each, before the 8-clock loop starts counting.
            .expect_output_ff(109)
            .build()
            .unwrap();
        expectations.verify(&res).expect("Verification failed");
    }
}
