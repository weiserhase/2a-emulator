//! What can be observed about a finished run, and how it is compared.
//!
//! An assertion is a [`Probe`] — *what to read* — paired with a [`Matcher`] —
//! *how to compare it*. Splitting them that way means `n + m` variants instead
//! of `n * m`, and it keeps the observed value structured, so a report can say
//!
//! ```text
//! FF        expected 0x2A (42)    found 0x07 (7)
//! ```
//!
//! rather than "assertion 3 failed". Most users never name either type: the
//! `expect_*` methods on [`TestCase`](crate::testbench::TestCase) build the
//! pairs for them.

use std::{borrow::Cow, fmt, sync::Arc};

use crate::machine::{Machine, RegisterNumber, State, UioPin, DAICR, DAISR, DASR, MISR};

use super::RunOutcome;

/// Something that can be read off a machine after a run.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Probe {
    /// Whether the machine is running, stopped, or stopped by an error.
    State,
    /// How many cycles the run took.
    Cycles,
    /// Output register `FE`.
    OutputFe,
    /// Output register `FF`.
    OutputFf,
    /// One of the eight registers. `R3` is the program counter, `R4` the flag
    /// register and `R5` the stack pointer.
    Register(RegisterNumber),
    /// The flag register, as raw bits: `C` is bit 0, `Z` bit 1, `N` bit 2 and
    /// `IE` bit 3.
    Flags,
    /// The stack pointer, `R5`.
    StackPointer,
    /// How far the stack has grown below `base`.
    ///
    /// The stack grows downward from wherever `LDSP` put it, so `base` is the
    /// value the program loaded, usually `0xEF`.
    StackDepth { base: u8 },
    /// One byte of memory.
    Memory(u8),
    /// A run of memory, `len` bytes starting at `start`.
    MemoryRange { start: u8, len: usize },
    /// The DAC value at analog output AO1 on the MR2DA2.
    DigitalOutput1,
    /// The DAC value at analog output AO2 on the MR2DA2.
    DigitalOutput2,
    /// The voltage at analog output AO1.
    AnalogOutput1,
    /// The voltage at analog output AO2.
    AnalogOutput2,
    /// The board status register: jumpers, comparators, UIO levels, fan.
    Dasr,
    /// The board interrupt status register.
    Daisr,
    /// The board interrupt control register.
    Daicr,
    /// The minibus interrupt status register.
    Misr,
    /// The emulated fan speed.
    FanRpm,
    /// The digital input P-DI1 on the MR2DA2.
    DigitalInput1,
    /// The level currently on a universal I/O pin.
    UioLevel(UioPin),
    /// Whether the program has configured a universal I/O pin as an *output*.
    ///
    /// A pin configured as an output ignores anything a testbench drives onto
    /// it, so this is worth asserting when a square wave appears to do nothing.
    UioIsOutput(UioPin),
    /// Any address the bus can read.
    ///
    /// The escape hatch for observables that have no probe of their own — the
    /// UART status register at `0xFB`, say. See the memory map for what each
    /// address gives.
    Bus(u8),
}

impl Probe {
    /// Read this observable off a finished run.
    pub fn read(&self, machine: &Machine, cycles: usize) -> Value {
        match self {
            Probe::State => Value::State(machine.state()),
            Probe::Cycles => Value::Count(cycles),
            Probe::OutputFe => Value::Byte(machine.bus().output_fe()),
            Probe::OutputFf => Value::Byte(machine.bus().output_ff()),
            Probe::Register(register) => Value::Byte(*machine.registers().get(*register)),
            Probe::Flags => Value::Bits(machine.registers().flags().bits()),
            Probe::StackPointer => Value::Byte(*machine.registers().get(RegisterNumber::R5)),
            Probe::StackDepth { base } => {
                let stack_pointer = *machine.registers().get(RegisterNumber::R5);
                Value::Count(base.wrapping_sub(stack_pointer) as usize)
            }
            Probe::Memory(address) => Value::Byte(machine.bus().read(*address)),
            Probe::MemoryRange { start, len } => Value::Bytes(
                (0..*len)
                    .map(|offset| machine.bus().read(start.wrapping_add(offset as u8)))
                    .collect(),
            ),
            Probe::DigitalOutput1 => Value::Byte(*machine.bus().board().digital_output1()),
            Probe::DigitalOutput2 => Value::Byte(*machine.bus().board().digital_output2()),
            Probe::AnalogOutput1 => Value::Volts(machine.bus().board().analog_outputs()[0]),
            Probe::AnalogOutput2 => Value::Volts(machine.bus().board().analog_outputs()[1]),
            Probe::Dasr => Value::Bits(machine.bus().board().dasr().bits()),
            Probe::Daisr => Value::Bits(machine.bus().board().daisr().bits()),
            Probe::Daicr => Value::Bits(machine.bus().board().daicr().bits()),
            // MISR has no accessor of its own, but the bus exposes it at 0xF9.
            Probe::Misr => Value::Bits(machine.bus().read(0xF9)),
            Probe::FanRpm => Value::Count(*machine.bus().board().fan_rpm()),
            Probe::DigitalInput1 => Value::Byte(*machine.bus().board().digital_input1()),
            Probe::UioLevel(pin) => {
                Value::Bool(machine.bus().board().dasr().contains(pin.dasr_bit()))
            }
            Probe::UioIsOutput(pin) => Value::Bool(machine.bus().board().uio_dir()[pin.index()]),
            Probe::Bus(address) => Value::Byte(machine.bus().read(*address)),
        }
    }

    /// A short name for this observable, for use in reports.
    pub fn label(&self) -> Cow<'static, str> {
        match self {
            Probe::State => "state".into(),
            Probe::Cycles => "cycles".into(),
            Probe::OutputFe => "FE".into(),
            Probe::OutputFf => "FF".into(),
            Probe::Register(register) => format!("{register:?}").into(),
            Probe::Flags => "flags".into(),
            Probe::StackPointer => "SP".into(),
            Probe::StackDepth { base } => format!("stack depth below {base:#04X}").into(),
            Probe::Memory(address) => format!("mem[{address:#04X}]").into(),
            Probe::MemoryRange { start, len } => format!(
                "mem[{:#04X}..{:#04X}]",
                start,
                start.wrapping_add(*len as u8)
            )
            .into(),
            Probe::DigitalOutput1 => "DO1".into(),
            Probe::DigitalOutput2 => "DO2".into(),
            Probe::AnalogOutput1 => "AO1".into(),
            Probe::AnalogOutput2 => "AO2".into(),
            Probe::Dasr => "DASR".into(),
            Probe::Daisr => "DAISR".into(),
            Probe::Daicr => "DAICR".into(),
            Probe::Misr => "MISR".into(),
            Probe::FanRpm => "fan rpm".into(),
            Probe::DigitalInput1 => "DI1".into(),
            Probe::UioLevel(pin) => pin.name().into(),
            Probe::UioIsOutput(pin) => format!("{pin} direction").into(),
            Probe::Bus(address) => format!("bus[{address:#04X}]").into(),
        }
    }
}

/// A value read by a [`Probe`].
///
/// The variants exist so a report can render each observable the way it is
/// naturally read — a byte in both hex and decimal, a register full of flags in
/// binary, a DAC output in volts.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Value {
    State(State),
    Byte(u8),
    Bytes(Vec<u8>),
    Bool(bool),
    Count(usize),
    Volts(f32),
    Bits(u8),
}

impl Value {
    /// The name of this value's kind, for type-mismatch messages.
    pub const fn kind(&self) -> &'static str {
        match self {
            Value::State(_) => "a state",
            Value::Byte(_) => "a byte",
            Value::Bytes(_) => "a range of bytes",
            Value::Bool(_) => "a level",
            Value::Count(_) => "a count",
            Value::Volts(_) => "a voltage",
            Value::Bits(_) => "a bit pattern",
        }
    }

    /// This value as a number, for the ordering matchers.
    fn as_number(&self) -> Option<usize> {
        match self {
            Value::Byte(byte) | Value::Bits(byte) => Some(*byte as usize),
            Value::Count(count) => Some(*count),
            Value::Bool(level) => Some(*level as usize),
            _ => None,
        }
    }
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Value::State(state) => write!(f, "{state:?}"),
            Value::Byte(byte) => write!(f, "{byte:#04X} ({byte})"),
            Value::Bytes(bytes) => {
                f.write_str("[")?;
                for (index, byte) in bytes.iter().enumerate() {
                    if index > 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "{byte:#04X}")?;
                }
                f.write_str("]")
            }
            Value::Bool(level) => f.write_str(if *level { "high" } else { "low" }),
            Value::Count(count) => write!(f, "{count}"),
            Value::Volts(volts) => write!(f, "{volts:.3} V"),
            Value::Bits(bits) => write!(f, "{bits:#010b}"),
        }
    }
}

/// A [`Matcher`] was given a value of a kind it cannot compare.
///
/// This is reported as a failed assertion rather than a panic: a testbench
/// grading unfamiliar programs should never abort because one expectation was
/// built wrong.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeMismatch {
    /// What the matcher can compare, i.e. `"a count"`.
    pub expected: &'static str,
    /// What it was given.
    pub found: &'static str,
}

impl fmt::Display for TypeMismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "cannot compare {} against {}", self.found, self.expected)
    }
}

/// How an observed [`Value`] is compared against an expectation.
#[derive(Clone)]
#[non_exhaustive]
pub enum Matcher {
    Equals(Value),
    NotEquals(Value),
    /// Numeric, inclusive.
    AtLeast(Value),
    /// Numeric, inclusive.
    AtMost(Value),
    /// Numeric, inclusive at both ends.
    Between {
        low: Value,
        high: Value,
    },
    OneOf(Vec<Value>),
    /// For voltages, where exact equality is meaningless.
    Approx {
        target: f32,
        tolerance: f32,
    },
    /// Every one of these bits must be set.
    BitsSet(u8),
    /// Every one of these bits must be clear.
    BitsClear(u8),
    /// Anything else.
    Predicate {
        description: Cow<'static, str>,
        #[allow(clippy::type_complexity)]
        test: Arc<dyn Fn(&Value) -> bool + Send + Sync>,
    },
}

impl Matcher {
    /// Build a [`Matcher::Predicate`].
    pub fn predicate(
        description: impl Into<Cow<'static, str>>,
        test: impl Fn(&Value) -> bool + Send + Sync + 'static,
    ) -> Self {
        Matcher::Predicate {
            description: description.into(),
            test: Arc::new(test),
        }
    }

    /// Does `found` satisfy this matcher?
    ///
    /// Returns [`TypeMismatch`] — never panics — when the matcher cannot
    /// compare a value of that kind at all.
    pub fn check(&self, found: &Value) -> Result<bool, TypeMismatch> {
        match self {
            Matcher::Equals(expected) => Ok(equal(expected, found)),
            Matcher::NotEquals(expected) => Ok(!equal(expected, found)),
            Matcher::AtLeast(expected) => Ok(compare(expected, found)? >= 0),
            Matcher::AtMost(expected) => Ok(compare(expected, found)? <= 0),
            Matcher::Between { low, high } => {
                Ok(compare(low, found)? >= 0 && compare(high, found)? <= 0)
            }
            Matcher::OneOf(expected) => Ok(expected.iter().any(|value| equal(value, found))),
            Matcher::Approx { target, tolerance } => match found {
                Value::Volts(volts) => Ok((volts - target).abs() <= *tolerance),
                other => Err(TypeMismatch {
                    expected: "a voltage",
                    found: other.kind(),
                }),
            },
            Matcher::BitsSet(mask) => Ok(bits(found)? & mask == *mask),
            Matcher::BitsClear(mask) => Ok(bits(found)? & mask == 0),
            Matcher::Predicate { test, .. } => Ok(test(found)),
        }
    }

    /// How this matcher reads in a report, i.e. `"== 0x2A (42)"`.
    pub fn describe(&self) -> String {
        match self {
            Matcher::Equals(value) => format!("== {value}"),
            Matcher::NotEquals(value) => format!("!= {value}"),
            Matcher::AtLeast(value) => format!(">= {value}"),
            Matcher::AtMost(value) => format!("<= {value}"),
            Matcher::Between { low, high } => format!("in {low}..={high}"),
            Matcher::OneOf(values) => {
                let rendered: Vec<String> = values.iter().map(ToString::to_string).collect();
                format!("one of [{}]", rendered.join(", "))
            }
            Matcher::Approx { target, tolerance } => {
                format!("{target:.3} V +/- {tolerance:.3} V")
            }
            Matcher::BitsSet(mask) => format!("has bits {mask:#010b} set"),
            Matcher::BitsClear(mask) => format!("has bits {mask:#010b} clear"),
            Matcher::Predicate { description, .. } => description.to_string(),
        }
    }
}

impl fmt::Debug for Matcher {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Matcher({})", self.describe())
    }
}

/// Compare two values for equality, tolerating a small error on voltages.
fn equal(expected: &Value, found: &Value) -> bool {
    match (expected, found) {
        // Never compare voltages with bare `==`.
        (Value::Volts(a), Value::Volts(b)) => (a - b).abs() <= f32::EPSILON,
        (a, b) => a == b,
    }
}

/// `found` versus `expected`, as a sign, for the ordering matchers.
fn compare(expected: &Value, found: &Value) -> Result<i8, TypeMismatch> {
    let (Some(expected_number), Some(found_number)) = (expected.as_number(), found.as_number())
    else {
        return Err(TypeMismatch {
            expected: "a number",
            found: found.kind(),
        });
    };
    Ok(match found_number.cmp(&expected_number) {
        std::cmp::Ordering::Less => -1,
        std::cmp::Ordering::Equal => 0,
        std::cmp::Ordering::Greater => 1,
    })
}

/// A value's bits, for the bit-mask matchers.
fn bits(found: &Value) -> Result<u8, TypeMismatch> {
    match found {
        Value::Bits(bits) | Value::Byte(bits) => Ok(*bits),
        other => Err(TypeMismatch {
            expected: "a bit pattern",
            found: other.kind(),
        }),
    }
}

/// One expectation about a finished run.
#[derive(Clone)]
#[non_exhaustive]
pub enum Assertion {
    /// Read an observable and compare it.
    Check {
        probe: Probe,
        matcher: Matcher,
        /// An optional note, shown alongside a failure.
        note: Option<Cow<'static, str>>,
    },
    /// Anything the probes cannot express.
    ///
    /// The closure returns `Err` with the message to report on failure.
    Custom {
        label: Cow<'static, str>,
        #[allow(clippy::type_complexity)]
        check: Arc<dyn Fn(&RunOutcome) -> Result<(), String> + Send + Sync>,
    },
}

impl Assertion {
    /// Read `probe` and compare it with `matcher`.
    pub fn check(probe: Probe, matcher: Matcher) -> Self {
        Assertion::Check {
            probe,
            matcher,
            note: None,
        }
    }

    /// Attach a note, shown alongside a failure of this assertion.
    pub fn with_note(mut self, text: impl Into<Cow<'static, str>>) -> Self {
        if let Assertion::Check { note, .. } = &mut self {
            *note = Some(text.into());
        }
        self
    }

    /// An assertion whose logic is a closure over the whole run.
    pub fn custom(
        label: impl Into<Cow<'static, str>>,
        check: impl Fn(&RunOutcome) -> Result<(), String> + Send + Sync + 'static,
    ) -> Self {
        Assertion::Custom {
            label: label.into(),
            check: Arc::new(check),
        }
    }

    /// The name of what this assertion is about.
    pub fn label(&self) -> Cow<'static, str> {
        match self {
            Assertion::Check { probe, .. } => probe.label(),
            Assertion::Custom { label, .. } => label.clone(),
        }
    }
}

impl fmt::Debug for Assertion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Assertion::Check {
                probe,
                matcher,
                note,
            } => f
                .debug_struct("Assertion::Check")
                .field("probe", probe)
                .field("matcher", &matcher.describe())
                .field("note", note)
                .finish(),
            Assertion::Custom { label, .. } => f
                .debug_struct("Assertion::Custom")
                .field("label", label)
                .finish(),
        }
    }
}

/// Convenience conversions, so the `expect_*` helpers stay one line each.
impl From<u8> for Value {
    fn from(byte: u8) -> Self {
        Value::Byte(byte)
    }
}

impl From<usize> for Value {
    fn from(count: usize) -> Self {
        Value::Count(count)
    }
}

impl From<bool> for Value {
    fn from(level: bool) -> Self {
        Value::Bool(level)
    }
}

impl From<State> for Value {
    fn from(state: State) -> Self {
        Value::State(state)
    }
}

impl From<DASR> for Value {
    fn from(flags: DASR) -> Self {
        Value::Bits(flags.bits())
    }
}

impl From<DAISR> for Value {
    fn from(flags: DAISR) -> Self {
        Value::Bits(flags.bits())
    }
}

impl From<DAICR> for Value {
    fn from(flags: DAICR) -> Self {
        Value::Bits(flags.bits())
    }
}

impl From<MISR> for Value {
    fn from(flags: MISR) -> Self {
        Value::Bits(flags.bits())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::machine::{Flags, MachineConfig};

    fn machine() -> Machine {
        Machine::new(MachineConfig::default())
    }

    #[test]
    fn probes_read_what_their_names_say() {
        let mut machine = machine();
        machine
            .raw_mut()
            .registers_mut()
            .set(RegisterNumber::R0, 42);
        machine
            .raw_mut()
            .registers_mut()
            .set(RegisterNumber::R5, 0xE0);
        machine
            .raw_mut()
            .registers_mut()
            .set_flags(Flags::CARRY_FLAG);
        machine.raw_mut().bus_mut().write(0xFE, 7);
        machine.raw_mut().bus_mut().write(0xFF, 9);
        machine.raw_mut().bus_mut().write(0x20, 1);
        machine.raw_mut().bus_mut().write(0x21, 2);
        machine.set_digital_input1(3);
        machine.set_uio(UioPin::Uio2, true);

        assert_eq!(Probe::State.read(&machine, 0), Value::State(State::Running));
        assert_eq!(Probe::Cycles.read(&machine, 17), Value::Count(17));
        assert_eq!(Probe::OutputFe.read(&machine, 0), Value::Byte(7));
        assert_eq!(Probe::OutputFf.read(&machine, 0), Value::Byte(9));
        assert_eq!(
            Probe::Register(RegisterNumber::R0).read(&machine, 0),
            Value::Byte(42)
        );
        assert_eq!(Probe::Flags.read(&machine, 0), Value::Bits(0b0001));
        assert_eq!(Probe::StackPointer.read(&machine, 0), Value::Byte(0xE0));
        assert_eq!(
            Probe::StackDepth { base: 0xEF }.read(&machine, 0),
            Value::Count(0x0F)
        );
        assert_eq!(Probe::Memory(0x20).read(&machine, 0), Value::Byte(1));
        assert_eq!(
            Probe::MemoryRange {
                start: 0x20,
                len: 2
            }
            .read(&machine, 0),
            Value::Bytes(vec![1, 2])
        );
        assert_eq!(Probe::DigitalInput1.read(&machine, 0), Value::Byte(3));
        assert_eq!(
            Probe::UioLevel(UioPin::Uio2).read(&machine, 0),
            Value::Bool(true)
        );
        assert_eq!(
            Probe::UioLevel(UioPin::Uio1).read(&machine, 0),
            Value::Bool(false)
        );
        assert_eq!(
            Probe::UioIsOutput(UioPin::Uio1).read(&machine, 0),
            Value::Bool(false)
        );
        assert_eq!(Probe::Bus(0x20).read(&machine, 0), Value::Byte(1));

        // The board registers are readable both directly and off the bus. The
        // dedicated probes render as bits and the generic one as a byte, so
        // compare the underlying numbers rather than the values.
        for (probe, address) in [
            (Probe::Dasr, 0xF1),
            (Probe::Daisr, 0xF3),
            (Probe::Misr, 0xF9),
        ] {
            let (Value::Bits(direct), Value::Byte(via_bus)) = (
                probe.read(&machine, 0),
                Probe::Bus(address).read(&machine, 0),
            ) else {
                panic!("{:?} should read as bits, and the bus as a byte", probe);
            };
            assert_eq!(
                direct, via_bus,
                "{probe:?} disagrees with bus[{address:#04X}]"
            );
        }
    }

    #[test]
    fn analog_probes_report_volts() {
        let mut machine = machine();
        machine.raw_mut().bus_mut().write(0xF4, 0xFF);
        assert!(matches!(
            Probe::AnalogOutput1.read(&machine, 0),
            Value::Volts(_)
        ));
        assert!(matches!(
            Probe::DigitalOutput1.read(&machine, 0),
            Value::Byte(_)
        ));
    }

    #[test]
    fn every_probe_has_a_label() {
        let probes = [
            Probe::State,
            Probe::Cycles,
            Probe::OutputFe,
            Probe::OutputFf,
            Probe::Register(RegisterNumber::R3),
            Probe::Flags,
            Probe::StackPointer,
            Probe::StackDepth { base: 0xEF },
            Probe::Memory(0x20),
            Probe::MemoryRange {
                start: 0x20,
                len: 4,
            },
            Probe::DigitalOutput1,
            Probe::DigitalOutput2,
            Probe::AnalogOutput1,
            Probe::AnalogOutput2,
            Probe::Dasr,
            Probe::Daisr,
            Probe::Daicr,
            Probe::Misr,
            Probe::FanRpm,
            Probe::DigitalInput1,
            Probe::UioLevel(UioPin::Uio1),
            Probe::UioIsOutput(UioPin::Uio3),
            Probe::Bus(0xFB),
        ];
        for probe in probes {
            assert!(!probe.label().is_empty(), "{:?} has no label", probe);
        }
    }

    #[test]
    fn equality_matchers() {
        assert_eq!(
            Matcher::Equals(Value::Byte(42)).check(&Value::Byte(42)),
            Ok(true)
        );
        assert_eq!(
            Matcher::Equals(Value::Byte(42)).check(&Value::Byte(7)),
            Ok(false)
        );
        assert_eq!(
            Matcher::NotEquals(Value::Byte(42)).check(&Value::Byte(7)),
            Ok(true)
        );
        // Different kinds are simply unequal, not an error.
        assert_eq!(
            Matcher::Equals(Value::Byte(1)).check(&Value::Count(1)),
            Ok(false)
        );
    }

    #[test]
    fn ordering_matchers() {
        assert_eq!(
            Matcher::AtMost(Value::Count(10)).check(&Value::Count(10)),
            Ok(true)
        );
        assert_eq!(
            Matcher::AtMost(Value::Count(10)).check(&Value::Count(11)),
            Ok(false)
        );
        assert_eq!(
            Matcher::AtLeast(Value::Count(10)).check(&Value::Count(10)),
            Ok(true)
        );
        assert_eq!(
            Matcher::AtLeast(Value::Count(10)).check(&Value::Count(9)),
            Ok(false)
        );
        let between = Matcher::Between {
            low: Value::Count(5),
            high: Value::Count(10),
        };
        assert_eq!(between.check(&Value::Count(5)), Ok(true));
        assert_eq!(between.check(&Value::Count(10)), Ok(true));
        assert_eq!(between.check(&Value::Count(4)), Ok(false));
        assert_eq!(between.check(&Value::Count(11)), Ok(false));
    }

    #[test]
    fn a_type_mismatch_is_an_error_not_a_panic() {
        let mismatch = Matcher::AtLeast(Value::Count(1))
            .check(&Value::State(State::Running))
            .expect_err("a state has no ordering");
        assert_eq!(mismatch.found, "a state");
        assert!(Matcher::Approx {
            target: 1.0,
            tolerance: 0.1
        }
        .check(&Value::Byte(1))
        .is_err());
        assert!(Matcher::BitsSet(0b1)
            .check(&Value::State(State::Running))
            .is_err());
    }

    #[test]
    fn bit_matchers() {
        assert_eq!(
            Matcher::BitsSet(0b0110).check(&Value::Bits(0b0111)),
            Ok(true)
        );
        assert_eq!(
            Matcher::BitsSet(0b1110).check(&Value::Bits(0b0111)),
            Ok(false)
        );
        assert_eq!(
            Matcher::BitsClear(0b1000).check(&Value::Bits(0b0111)),
            Ok(true)
        );
        assert_eq!(
            Matcher::BitsClear(0b0001).check(&Value::Bits(0b0111)),
            Ok(false)
        );
    }

    #[test]
    fn approx_and_one_of_and_predicate() {
        let approx = Matcher::Approx {
            target: 2.5,
            tolerance: 0.05,
        };
        assert_eq!(approx.check(&Value::Volts(2.53)), Ok(true));
        assert_eq!(approx.check(&Value::Volts(2.6)), Ok(false));

        let one_of = Matcher::OneOf(vec![Value::Byte(1), Value::Byte(2)]);
        assert_eq!(one_of.check(&Value::Byte(2)), Ok(true));
        assert_eq!(one_of.check(&Value::Byte(3)), Ok(false));

        let even = Matcher::predicate(
            "is even",
            |value| matches!(value, Value::Byte(byte) if byte % 2 == 0),
        );
        assert_eq!(even.check(&Value::Byte(4)), Ok(true));
        assert_eq!(even.check(&Value::Byte(5)), Ok(false));
        assert_eq!(even.describe(), "is even");
    }

    #[test]
    fn values_render_readably() {
        assert_eq!(Value::Byte(42).to_string(), "0x2A (42)");
        assert_eq!(Value::Bits(0b0010_1010).to_string(), "0b00101010");
        assert_eq!(Value::Count(17).to_string(), "17");
        assert_eq!(Value::Bool(true).to_string(), "high");
        assert_eq!(Value::Volts(2.5).to_string(), "2.500 V");
        assert_eq!(Value::Bytes(vec![1, 2]).to_string(), "[0x01, 0x02]");
        assert_eq!(Value::State(State::Stopped).to_string(), "Stopped");
    }

    #[test]
    fn matchers_describe_themselves() {
        assert_eq!(Matcher::Equals(Value::Byte(42)).describe(), "== 0x2A (42)");
        assert_eq!(Matcher::AtMost(Value::Count(500)).describe(), "<= 500");
        assert_eq!(
            Matcher::Between {
                low: Value::Count(1),
                high: Value::Count(2)
            }
            .describe(),
            "in 1..=2"
        );
        assert_eq!(
            Matcher::BitsSet(0b0100_0000).describe(),
            "has bits 0b01000000 set"
        );
    }
}
