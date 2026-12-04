//! The universal I/O pins and the square waves that can be driven onto them.
//!
//! The MR2DA2 extension board carries three universal I/O pins, UIO1 to UIO3.
//! [`Machine`] has a `set_universal_input_outputN` method for each of them, but
//! nothing that takes the pin as a *value* — so every piece of code that wants
//! to drive a pin chosen at run time ends up writing the same `match`. [`UioPin`]
//! is that missing value, and [`Machine::set_uio`] is that missing method.
//!
//! [`SquareWave`] builds on it. Driving a square wave onto a pin is the way to
//! give a program a periodic external signal — a sensor, a rotary encoder, a
//! clock — and it is spelled out identically in the runner, in the machine
//! tests and in the interactive frontend. This is the one implementation.

use super::{Machine, DASR};

/// One of the three universal I/O pins on the MR2DA2 extension board.
///
/// ```
/// # use emulator_2a_lib::machine::UioPin;
/// assert_eq!(UioPin::Uio1.index(), 0);
/// assert_eq!(UioPin::from_index(2), Some(UioPin::Uio3));
/// assert_eq!(UioPin::from_index(3), None);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum UioPin {
    Uio1,
    Uio2,
    Uio3,
}

impl UioPin {
    /// All three pins, in order.
    pub const ALL: [UioPin; 3] = [UioPin::Uio1, UioPin::Uio2, UioPin::Uio3];

    /// The zero-based index of this pin, i.e. `UioPin::Uio1` is `0`.
    pub const fn index(self) -> usize {
        match self {
            UioPin::Uio1 => 0,
            UioPin::Uio2 => 1,
            UioPin::Uio3 => 2,
        }
    }

    /// The pin with the given zero-based index, or [`None`] if there is none.
    pub const fn from_index(index: usize) -> Option<Self> {
        match index {
            0 => Some(UioPin::Uio1),
            1 => Some(UioPin::Uio2),
            2 => Some(UioPin::Uio3),
            _ => None,
        }
    }

    /// The bit this pin occupies in the board status register [`DASR`].
    pub const fn dasr_bit(self) -> DASR {
        match self {
            UioPin::Uio1 => DASR::UIO_1,
            UioPin::Uio2 => DASR::UIO_2,
            UioPin::Uio3 => DASR::UIO_3,
        }
    }

    /// The pin's name, i.e. `"UIO1"`.
    pub const fn name(self) -> &'static str {
        match self {
            UioPin::Uio1 => "UIO1",
            UioPin::Uio2 => "UIO2",
            UioPin::Uio3 => "UIO3",
        }
    }
}

impl std::fmt::Display for UioPin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// A square wave to drive onto a universal I/O pin, measured in clock cycles.
///
/// The wave is a pure function of the cycle number: there is no state to
/// advance and no way for it to drift. [`level_at`](SquareWave::level_at) says
/// what the pin should be at a given cycle, and
/// [`drive`](SquareWave::drive) puts that level on the machine.
///
/// A wave starts **low**, so the first edge a program sees is a rising one.
/// [`starting_high`](SquareWave::starting_high) flips that.
///
/// ```
/// # use emulator_2a_lib::machine::SquareWave;
/// // 3 cycles low, 3 cycles high, and so on.
/// let wave = SquareWave::new(3);
/// let levels: Vec<bool> = (0..8).map(|cycle| wave.level_at(cycle)).collect();
/// assert_eq!(levels, [false, false, false, true, true, true, false, false]);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SquareWave {
    half_period: usize,
    start_cycle: usize,
    start_high: bool,
}

impl SquareWave {
    /// A wave that spends `half_period` cycles at each level, starting low.
    ///
    /// A `half_period` of `0` is a wave that never changes: it is held low
    /// forever. That is the same thing the runner has always done with a
    /// half-period of zero, and it keeps "no wave configured" from being a
    /// special case at every call site.
    pub const fn new(half_period: usize) -> Self {
        SquareWave {
            half_period,
            start_cycle: 0,
            start_high: false,
        }
    }

    /// A wave of `frequency` Hertz on a machine clocked at `clock_frequency` Hertz.
    ///
    /// Returns [`None`] if the arguments do not describe a wave the machine can
    /// carry; see [`half_period_for_frequency`](super::half_period_for_frequency).
    ///
    /// ```
    /// # use emulator_2a_lib::machine::{SquareWave, DEFAULT_CLOCK_FREQUENCY};
    /// let wave = SquareWave::for_frequency(DEFAULT_CLOCK_FREQUENCY, 1_000.0).unwrap();
    /// assert_eq!(wave.half_period(), 1843);
    /// assert_eq!(SquareWave::for_frequency(DEFAULT_CLOCK_FREQUENCY, 0.0), None);
    /// ```
    pub fn for_frequency(clock_frequency: f64, frequency: f64) -> Option<Self> {
        match super::half_period_for_frequency(clock_frequency, frequency) {
            0 => None,
            half_period => Some(SquareWave::new(half_period)),
        }
    }

    /// Start the wave high instead of low, so the first edge is a falling one.
    pub const fn starting_high(mut self) -> Self {
        self.start_high = true;
        self
    }

    /// Hold the pin at its starting level until `cycle`, and only then begin.
    pub const fn starting_at(mut self, cycle: usize) -> Self {
        self.start_cycle = cycle;
        self
    }

    /// The number of cycles the wave spends at each level.
    pub const fn half_period(&self) -> usize {
        self.half_period
    }

    /// The number of cycles in a full period, i.e. twice the half-period.
    pub const fn period(&self) -> usize {
        self.half_period.saturating_mul(2)
    }

    /// The level the pin should be at during `cycle`.
    ///
    /// Before [`starting_at`](SquareWave::starting_at), and always for a
    /// half-period of `0`, this is the starting level.
    pub const fn level_at(&self, cycle: usize) -> bool {
        if self.half_period == 0 || cycle < self.start_cycle {
            return self.start_high;
        }
        let elapsed = cycle - self.start_cycle;
        let high = (elapsed / self.half_period) % 2 == 1;
        // `!=` is xor for `bool`: starting high inverts every level.
        high != self.start_high
    }

    /// Put the level for `cycle` onto `pin`.
    ///
    /// Call this before every clock edge. Note that a program which has
    /// configured the pin as an *output* makes this a silent no-op — the board
    /// ignores writes to a pin it is driving itself.
    pub fn drive(&self, machine: &mut Machine, pin: UioPin, cycle: usize) {
        machine.set_uio(pin, self.level_at(cycle));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn pin_indices_round_trip() {
        for pin in UioPin::ALL {
            assert_eq!(UioPin::from_index(pin.index()), Some(pin));
        }
        assert_eq!(UioPin::from_index(3), None);
    }

    #[test]
    fn pins_map_onto_their_dasr_bits() {
        assert_eq!(UioPin::Uio1.dasr_bit(), DASR::UIO_1);
        assert_eq!(UioPin::Uio2.dasr_bit(), DASR::UIO_2);
        assert_eq!(UioPin::Uio3.dasr_bit(), DASR::UIO_3);
    }

    #[test]
    fn a_wave_starts_low_so_the_first_edge_is_rising() {
        let wave = SquareWave::new(2);
        assert_eq!(
            (0..8).map(|c| wave.level_at(c)).collect::<Vec<_>>(),
            [false, false, true, true, false, false, true, true]
        );
    }

    #[test]
    fn starting_high_inverts_every_level() {
        let low = SquareWave::new(3);
        let high = SquareWave::new(3).starting_high();
        for cycle in 0..40 {
            assert_ne!(low.level_at(cycle), high.level_at(cycle));
        }
    }

    #[test]
    fn a_wave_is_held_at_its_starting_level_before_it_starts() {
        let wave = SquareWave::new(2).starting_at(5);
        assert_eq!(
            (0..11).map(|c| wave.level_at(c)).collect::<Vec<_>>(),
            [false, false, false, false, false, false, false, true, true, false, false]
        );
    }

    #[test]
    fn a_half_period_of_zero_never_changes() {
        let wave = SquareWave::new(0);
        assert!((0..1_000).all(|c| !wave.level_at(c)));
        let wave = SquareWave::new(0).starting_high();
        assert!((0..1_000).all(|c| wave.level_at(c)));
    }

    proptest! {
        /// The level must match the expression that every hand-rolled square
        /// wave generator in this repository used before this type existed.
        #[test]
        fn level_at_matches_the_expression_it_replaces(
            half_period in 1usize..=1_000,
            cycle in 0usize..100_000,
        ) {
            let expected = (cycle / half_period) % 2 == 1;
            prop_assert_eq!(SquareWave::new(half_period).level_at(cycle), expected);
        }
    }
}
