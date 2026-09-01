//! Things done *to* the machine while it runs, and when they happen.
//!
//! Setting the inputs once before a run is what [`MachineConfig`](crate::machine::MachineConfig) is for. This
//! module covers everything that has to change *during* one: an input register
//! adjusted partway through, a key interrupt at a chosen moment, a reset, a
//! square wave held on a universal I/O pin for the whole run.

use std::{borrow::Cow, fmt, sync::Arc};

use crate::machine::{Machine, SquareWave, UioPin};

/// Something done to the machine between two clock edges.
///
/// A closed set, plus [`Stimulus::Custom`] for anything else. Being closed is
/// what lets a report say *what* was done — "cpu reset at 9000" — instead of
/// "some closure ran".
#[derive(Clone)]
#[non_exhaustive]
pub enum Stimulus {
    InputFc(u8),
    InputFd(u8),
    InputFe(u8),
    InputFf(u8),
    DigitalInput1(u8),
    AnalogInput1(f32),
    AnalogInput2(f32),
    Temp(f32),
    Jumper1(bool),
    Jumper2(bool),
    /// Set a universal I/O pin. A no-op if the program made the pin an output.
    Uio(UioPin, bool),
    /// The INTERRUPT key. Gated by MICR bit 0, which the program must set.
    KeyInterrupt,
    /// The CONTINUE key: `Stopped` becomes `Running` again.
    KeyContinue,
    CpuReset,
    MasterReset,
    /// Anything else, including everything reachable through
    /// [`Machine::raw_mut`].
    Custom {
        label: Cow<'static, str>,
        #[allow(clippy::type_complexity)]
        action: Arc<dyn Fn(&mut Machine) + Send + Sync>,
    },
}

impl Stimulus {
    /// Build a [`Stimulus::Custom`].
    pub fn custom(
        label: impl Into<Cow<'static, str>>,
        action: impl Fn(&mut Machine) + Send + Sync + 'static,
    ) -> Self {
        Stimulus::Custom {
            label: label.into(),
            action: Arc::new(action),
        }
    }

    /// Apply this stimulus to `machine`.
    pub fn apply(&self, machine: &mut Machine) {
        match self {
            Stimulus::InputFc(byte) => machine.set_input_fc(*byte),
            Stimulus::InputFd(byte) => machine.set_input_fd(*byte),
            Stimulus::InputFe(byte) => machine.set_input_fe(*byte),
            Stimulus::InputFf(byte) => machine.set_input_ff(*byte),
            Stimulus::DigitalInput1(byte) => machine.set_digital_input1(*byte),
            Stimulus::AnalogInput1(volts) => machine.set_analog_input1(*volts),
            Stimulus::AnalogInput2(volts) => machine.set_analog_input2(*volts),
            Stimulus::Temp(volts) => machine.set_temp(*volts),
            Stimulus::Jumper1(plugged) => machine.set_jumper1(*plugged),
            Stimulus::Jumper2(plugged) => machine.set_jumper2(*plugged),
            Stimulus::Uio(pin, level) => machine.set_uio(*pin, *level),
            Stimulus::KeyInterrupt => machine.trigger_key_interrupt(),
            Stimulus::KeyContinue => machine.trigger_key_continue(),
            Stimulus::CpuReset => machine.cpu_reset(),
            Stimulus::MasterReset => machine.master_reset(),
            Stimulus::Custom { action, .. } => action(machine),
        }
    }

    /// How this stimulus reads in a report, i.e. `"FD = 0x07 (7)"`.
    pub fn describe(&self) -> String {
        match self {
            Stimulus::InputFc(byte) => format!("FC = {byte:#04X} ({byte})"),
            Stimulus::InputFd(byte) => format!("FD = {byte:#04X} ({byte})"),
            Stimulus::InputFe(byte) => format!("FE = {byte:#04X} ({byte})"),
            Stimulus::InputFf(byte) => format!("FF = {byte:#04X} ({byte})"),
            Stimulus::DigitalInput1(byte) => format!("DI1 = {byte:#04X} ({byte})"),
            Stimulus::AnalogInput1(volts) => format!("AI1 = {volts:.3} V"),
            Stimulus::AnalogInput2(volts) => format!("AI2 = {volts:.3} V"),
            Stimulus::Temp(volts) => format!("temperature = {volts:.3} V"),
            Stimulus::Jumper1(plugged) => format!("J1 {}", plug(*plugged)),
            Stimulus::Jumper2(plugged) => format!("J2 {}", plug(*plugged)),
            Stimulus::Uio(pin, level) => {
                format!("{pin} = {}", if *level { "high" } else { "low" })
            }
            Stimulus::KeyInterrupt => "key interrupt".to_string(),
            Stimulus::KeyContinue => "continue key".to_string(),
            Stimulus::CpuReset => "cpu reset".to_string(),
            Stimulus::MasterReset => "master reset".to_string(),
            Stimulus::Custom { label, .. } => label.to_string(),
        }
    }
}

fn plug(plugged: bool) -> &'static str {
    if plugged {
        "plugged"
    } else {
        "unplugged"
    }
}

impl fmt::Debug for Stimulus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Stimulus({})", self.describe())
    }
}

/// When a [`Stimulus`] fires.
///
/// Cycle numbers are zero-based and name the clock edge the stimulus takes
/// effect *before*, so a stimulus scheduled at cycle 0 is equivalent to setting
/// the same thing in the initial [`MachineConfig`](crate::machine::MachineConfig).
///
/// ```
/// # use emulator_2a_lib::testbench::Schedule;
/// let once = Schedule::at(5);
/// assert!(once.fires_at(5));
/// assert!(!once.fires_at(6));
///
/// let repeating = Schedule::every(3).from(3).until(9);
/// let firings: Vec<usize> = (0..15).filter(|c| repeating.fires_at(*c)).collect();
/// assert_eq!(firings, [3, 6, 9]);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Schedule {
    first: usize,
    period: Option<usize>,
    last: Option<usize>,
}

impl Schedule {
    /// Fire exactly once, before the given cycle.
    pub const fn at(cycle: usize) -> Self {
        Schedule {
            first: cycle,
            period: None,
            last: Some(cycle),
        }
    }

    /// Fire every `period` cycles, starting at cycle 0.
    ///
    /// A period of `0` never fires: repeating something infinitely often within
    /// a single cycle is not a thing anyone means.
    pub const fn every(period: usize) -> Self {
        Schedule {
            first: 0,
            period: Some(period),
            last: None,
        }
    }

    /// Fire before every single cycle.
    pub const fn always() -> Self {
        Schedule::every(1)
    }

    /// Do not fire before `first`.
    pub const fn from(mut self, first: usize) -> Self {
        self.first = first;
        // `at` pins `last` to the original cycle; moving the start moves it too.
        if self.period.is_none() {
            self.last = Some(first);
        }
        self
    }

    /// Do not fire after `last`, inclusive.
    pub const fn until(mut self, last: usize) -> Self {
        self.last = Some(last);
        self
    }

    /// Does this schedule fire before `cycle`?
    pub const fn fires_at(&self, cycle: usize) -> bool {
        if cycle < self.first {
            return false;
        }
        if let Some(last) = self.last {
            if cycle > last {
                return false;
            }
        }
        match self.period {
            None => cycle == self.first,
            Some(0) => false,
            Some(period) => (cycle - self.first).is_multiple_of(period),
        }
    }
}

impl From<usize> for Schedule {
    fn from(cycle: usize) -> Self {
        Schedule::at(cycle)
    }
}

/// A [`Stimulus`] together with the [`Schedule`] it fires on.
#[derive(Debug, Clone)]
pub struct ScheduledStimulus {
    pub schedule: Schedule,
    pub stimulus: Stimulus,
}

/// A square wave held on a universal I/O pin for the whole run.
///
/// Unlike a [`ScheduledStimulus`], a drive is re-applied before *every* cycle:
/// the level is a function of the cycle number, so it cannot drift.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Drive {
    pub pin: UioPin,
    pub wave: SquareWave,
}

impl Drive {
    /// Put this drive's level for `cycle` onto its pin.
    pub fn apply(&self, machine: &mut Machine, cycle: usize) {
        self.wave.drive(machine, self.pin, cycle);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::machine::{MachineConfig, RegisterNumber, State};

    fn machine() -> Machine {
        Machine::new(MachineConfig::default())
    }

    #[test]
    fn at_fires_once() {
        let schedule = Schedule::at(5);
        let firings: Vec<usize> = (0..20).filter(|c| schedule.fires_at(*c)).collect();
        assert_eq!(firings, [5]);
    }

    #[test]
    fn at_zero_fires_before_the_first_edge() {
        assert!(Schedule::at(0).fires_at(0));
    }

    #[test]
    fn every_fires_periodically_from_zero() {
        let schedule = Schedule::every(3);
        let firings: Vec<usize> = (0..10).filter(|c| schedule.fires_at(*c)).collect();
        assert_eq!(firings, [0, 3, 6, 9]);
    }

    #[test]
    fn always_fires_every_cycle() {
        assert!((0..50).all(|c| Schedule::always().fires_at(c)));
    }

    #[test]
    fn from_and_until_bound_a_repeating_schedule() {
        let schedule = Schedule::every(2).from(4).until(10);
        let firings: Vec<usize> = (0..20).filter(|c| schedule.fires_at(*c)).collect();
        assert_eq!(firings, [4, 6, 8, 10]);
    }

    #[test]
    fn from_moves_a_one_shot_schedule() {
        let schedule = Schedule::at(5).from(8);
        let firings: Vec<usize> = (0..20).filter(|c| schedule.fires_at(*c)).collect();
        assert_eq!(firings, [8]);
    }

    #[test]
    fn a_period_of_zero_never_fires() {
        let schedule = Schedule::every(0);
        assert!((0..100).all(|c| !schedule.fires_at(c)));
    }

    #[test]
    fn every_stimulus_changes_what_its_name_says() {
        let mut m = machine();

        Stimulus::InputFc(1).apply(&mut m);
        Stimulus::InputFd(2).apply(&mut m);
        Stimulus::InputFe(3).apply(&mut m);
        Stimulus::InputFf(4).apply(&mut m);
        assert_eq!(m.bus().read(0xFC), 1);
        assert_eq!(m.bus().read(0xFD), 2);
        assert_eq!(m.bus().read(0xFE), 3);
        assert_eq!(m.bus().read(0xFF), 4);

        Stimulus::DigitalInput1(9).apply(&mut m);
        assert_eq!(*m.bus().board().digital_input1(), 9);

        Stimulus::AnalogInput1(2.5).apply(&mut m);
        assert_eq!(m.bus().board().analog_inputs()[0], 2.5);
        Stimulus::AnalogInput2(1.5).apply(&mut m);
        assert_eq!(m.bus().board().analog_inputs()[1], 1.5);
        Stimulus::Temp(3.0).apply(&mut m);
        assert_eq!(*m.bus().board().temp(), 3.0);

        Stimulus::Jumper1(true).apply(&mut m);
        Stimulus::Jumper2(true).apply(&mut m);
        assert!(m.bus().board().dasr().contains(crate::machine::DASR::J1));
        assert!(m.bus().board().dasr().contains(crate::machine::DASR::J2));

        Stimulus::Uio(UioPin::Uio3, true).apply(&mut m);
        assert!(m.bus().board().dasr().contains(UioPin::Uio3.dasr_bit()));

        let custom = Stimulus::custom("set R0", |m: &mut Machine| {
            m.raw_mut().registers_mut().set(RegisterNumber::R0, 42)
        });
        custom.apply(&mut m);
        assert_eq!(*m.registers().get(RegisterNumber::R0), 42);
    }

    #[test]
    fn resets_and_keys_apply() {
        let mut m = machine();
        m.raw_mut().registers_mut().set(RegisterNumber::R0, 42);
        Stimulus::CpuReset.apply(&mut m);
        assert_eq!(*m.registers().get(RegisterNumber::R0), 0);

        m.set_input_fc(7);
        Stimulus::MasterReset.apply(&mut m);
        assert_eq!(m.bus().read(0xFC), 0, "a master reset clears the inputs");

        // A machine that has stopped can be continued.
        let mut m = machine();
        m.raw_mut().bus_mut().write(0x00, 0x01); // STOP
        while m.state() == State::Running {
            m.trigger_key_clock();
        }
        assert_eq!(m.state(), State::Stopped);
        Stimulus::KeyContinue.apply(&mut m);
        assert_eq!(m.state(), State::Running);
    }

    #[test]
    fn stimuli_describe_themselves() {
        assert_eq!(Stimulus::InputFd(7).describe(), "FD = 0x07 (7)");
        assert_eq!(Stimulus::CpuReset.describe(), "cpu reset");
        assert_eq!(Stimulus::Uio(UioPin::Uio1, true).describe(), "UIO1 = high");
        assert_eq!(Stimulus::Jumper1(true).describe(), "J1 plugged");
        assert_eq!(Stimulus::custom("wiggle", |_| {}).describe(), "wiggle");
    }

    #[test]
    fn a_drive_puts_the_wave_level_on_its_pin() {
        let mut m = machine();
        let drive = Drive {
            pin: UioPin::Uio1,
            wave: SquareWave::new(2),
        };
        let levels: Vec<bool> = (0..6)
            .map(|cycle| {
                drive.apply(&mut m, cycle);
                m.bus().board().dasr().contains(UioPin::Uio1.dasr_bit())
            })
            .collect();
        assert_eq!(levels, [false, false, true, true, false, false]);
    }
}
