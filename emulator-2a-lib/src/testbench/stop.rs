//! When a run ends.

use std::{borrow::Cow, fmt, sync::Arc};

use crate::machine::{Machine, State};

/// The default cycle budget for a case that does not set one.
///
/// Generous enough for any program that finishes, small enough that a program
/// which loops forever fails in milliseconds rather than hanging a test suite.
pub const DEFAULT_MAX_CYCLES: usize = 100_000;

/// What ends a run.
///
/// There is always a cycle budget: a testbench must terminate even when the
/// program under test does not.
#[derive(Clone)]
pub struct StopCondition {
    /// The most cycles to emulate. Always enforced.
    pub max_cycles: usize,
    /// Stop as soon as the machine is no longer `Running`. On by default.
    pub on_halt: bool,
    /// Stop when this says so, checked after every cycle.
    #[allow(clippy::type_complexity)]
    predicate: Option<(
        Cow<'static, str>,
        Arc<dyn Fn(&Machine, usize) -> bool + Send + Sync>,
    )>,
}

impl StopCondition {
    /// Stop after `max_cycles`, or as soon as the machine halts.
    pub fn new(max_cycles: usize) -> Self {
        StopCondition {
            max_cycles,
            on_halt: true,
            predicate: None,
        }
    }

    /// Also stop when `predicate` returns `true`.
    ///
    /// It is given the machine and the number of cycles emulated so far, after
    /// each clock edge.
    pub fn stop_when(
        &mut self,
        label: impl Into<Cow<'static, str>>,
        predicate: impl Fn(&Machine, usize) -> bool + Send + Sync + 'static,
    ) {
        self.predicate = Some((label.into(), Arc::new(predicate)));
    }

    /// Has the predicate, if there is one, fired?
    pub(crate) fn predicate_fired(&self, machine: &Machine, cycles: usize) -> Option<StopReason> {
        let (label, predicate) = self.predicate.as_ref()?;
        predicate(machine, cycles).then(|| StopReason::Predicate(label.clone()))
    }
}

impl Default for StopCondition {
    fn default() -> Self {
        StopCondition::new(DEFAULT_MAX_CYCLES)
    }
}

impl fmt::Debug for StopCondition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StopCondition")
            .field("max_cycles", &self.max_cycles)
            .field("on_halt", &self.on_halt)
            .field(
                "predicate",
                &self.predicate.as_ref().map(|(label, _)| label),
            )
            .finish()
    }
}

/// Why a run ended.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum StopReason {
    /// The machine left the `Running` state.
    Halted(State),
    /// The cycle budget ran out. For a program meant to halt, this means it
    /// did not.
    CycleLimit,
    /// A [`StopCondition::stop_when`] predicate fired.
    Predicate(Cow<'static, str>),
}

impl StopReason {
    /// Did the machine stop of its own accord, rather than being cut off?
    pub const fn is_halt(&self) -> bool {
        matches!(self, StopReason::Halted(_))
    }
}

impl fmt::Display for StopReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StopReason::Halted(state) => write!(f, "{state:?}"),
            StopReason::CycleLimit => f.write_str("cycle limit reached"),
            StopReason::Predicate(label) => write!(f, "stopped: {label}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::machine::MachineConfig;

    #[test]
    fn the_default_budget_is_finite() {
        assert_eq!(StopCondition::default().max_cycles, DEFAULT_MAX_CYCLES);
        assert!(StopCondition::default().on_halt);
    }

    #[test]
    fn a_predicate_reports_its_label() {
        let machine = Machine::new(MachineConfig::default());
        let mut stop = StopCondition::new(10);
        assert_eq!(stop.predicate_fired(&machine, 0), None);
        stop.stop_when("always", |_, _| true);
        assert_eq!(
            stop.predicate_fired(&machine, 0),
            Some(StopReason::Predicate("always".into()))
        );
        stop.stop_when("never", |_, _| false);
        assert_eq!(stop.predicate_fired(&machine, 0), None);
    }

    #[test]
    fn stop_reasons_render_readably() {
        assert_eq!(StopReason::Halted(State::Stopped).to_string(), "Stopped");
        assert_eq!(StopReason::CycleLimit.to_string(), "cycle limit reached");
        assert_eq!(
            StopReason::Predicate("wrote to FF".into()).to_string(),
            "stopped: wrote to FF"
        );
        assert!(StopReason::Halted(State::Stopped).is_halt());
        assert!(!StopReason::CycleLimit.is_halt());
    }
}
