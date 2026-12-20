//! The run loop.
//!
//! One place where a machine is built, driven and stopped. The ordering here is
//! deliberately the same as the one [`RunnerConfig::run`](crate::runner::RunnerConfig::run)
//! has always had, so the two agree cycle for cycle.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use crate::{
    compiler::AssemblerWarning,
    machine::{Machine, State, SupervisionWarning},
};

use super::{case::ResolvedCase, program::ProgramError, stop::StopReason};

/// What a single run produced.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct RunOutcome {
    /// The machine as the run left it. Everything observable is reachable here.
    pub machine: Machine,
    /// How many clock edges were emulated.
    ///
    /// In [`StepMode::Assembly`](crate::machine::StepMode::Assembly) this counts
    /// assembly instructions, not clock cycles.
    pub cycles: usize,
    /// Why the run ended.
    pub stop_reason: StopReason,
    /// How long the emulation itself took, excluding compilation.
    pub duration: Duration,
    /// Problems the program assembled despite.
    pub assembler_warnings: Vec<AssemblerWarning>,
}

impl RunOutcome {
    /// The state the machine ended in.
    pub fn state(&self) -> State {
        self.machine.state()
    }

    /// Limits the program broke that only the emulator supervises.
    pub fn supervision_warnings(&self) -> &[SupervisionWarning] {
        self.machine.supervision_warnings()
    }
}

/// Build a machine, drive it, and stop it.
///
/// The error is shared rather than owned because a [`Program`](super::Program)
/// compiles once and every case that failed to compile it sees the same
/// failure. [`ProgramError`] is not [`Clone`] — the underlying parser error is
/// not — so there is nothing to copy anyway.
pub(crate) fn execute(case: &ResolvedCase) -> Result<RunOutcome, Arc<ProgramError>> {
    let bytecode = case.program.compiled()?.clone();
    let assembler_warnings = bytecode.warnings.clone();

    // `new_with_program` loads *then* applies the configuration. Building with
    // `new` and calling `load` afterwards would look equivalent and silently
    // wipe every configured input, because `load` master-resets the machine.
    let mut machine = Machine::new_with_program(case.machine_config.clone(), bytecode);
    machine.set_step_mode(case.step_mode);
    machine.raw_mut().set_clock_frequency(case.clock_frequency);

    let started = Instant::now();
    let mut cycles = 0;
    let mut stop_reason = StopReason::CycleLimit;

    while cycles < case.stop.max_cycles {
        // Point stimuli first, then the continuous drives — the order the
        // runner has always used.
        for scheduled in &case.stimuli {
            if scheduled.schedule.fires_at(cycles) {
                scheduled.stimulus.apply(&mut machine);
            }
        }
        for drive in &case.drives {
            drive.apply(&mut machine, cycles);
        }

        machine.trigger_key_clock();
        cycles += 1;

        if let Some(reason) = case.stop.predicate_fired(&machine, cycles) {
            stop_reason = reason;
            break;
        }
        if case.stop.on_halt && machine.state() != State::Running {
            stop_reason = StopReason::Halted(machine.state());
            break;
        }
    }

    Ok(RunOutcome {
        machine,
        cycles,
        stop_reason,
        duration: started.elapsed(),
        assembler_warnings,
    })
}
