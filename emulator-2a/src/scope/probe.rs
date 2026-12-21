//! What the oscilloscope can probe: the pins and ports of the MR2DA2 board
//! and the output registers.
use emulator_2a_lib::machine::{Bus, DASR};

use std::fmt;

/// A signal of the machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signal {
    /// Analog output 1, the DAC behind DO1.
    Ao1,
    /// Analog output 2, the DAC behind DO2.
    Ao2,
    /// Analog input 1.
    Ai1,
    /// Analog input 2.
    Ai2,
    /// The temperature sensor's voltage.
    Temp,
    Uio1,
    Uio2,
    Uio3,
    /// Comparator 1: AI1 against AO1.
    Cp1,
    /// Comparator 2: AI2 or TEMP against AO2.
    Cp2,
    J1,
    J2,
    /// The fan's tacho signal.
    Fan,
    /// The 8-bit input port.
    Di1,
    /// The 8-bit output port 1.
    Do1,
    /// The 8-bit output port 2.
    Do2,
    /// The output register FE.
    Fe,
    /// The output register FF.
    Ff,
}

use Signal::*;

/// Every signal, with the name it is probed by.
const SIGNALS: &[(Signal, &str)] = &[
    (Ao1, "AO1"),
    (Ao2, "AO2"),
    (Ai1, "AI1"),
    (Ai2, "AI2"),
    (Temp, "TEMP"),
    (Uio1, "UIO1"),
    (Uio2, "UIO2"),
    (Uio3, "UIO3"),
    (Cp1, "CP1"),
    (Cp2, "CP2"),
    (J1, "J1"),
    (J2, "J2"),
    (Fan, "FAN"),
    (Di1, "DI1"),
    (Do1, "DO1"),
    (Do2, "DO2"),
    (Fe, "FE"),
    (Ff, "FF"),
];

/// How a probe's values are to be read.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    /// Volts from 0 up to the given maximum.
    Analog(f64),
    /// 0 or 1.
    Digital,
    /// A byte, 0 to 255.
    Byte,
}

/// A probe on a signal, or on a single bit of an 8-bit one: `AO1`, `FF.3`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Probe {
    signal: Signal,
    bit: Option<u8>,
}

impl Probe {
    pub const AO1: Probe = Probe {
        signal: Ao1,
        bit: None,
    };

    /// The probe called `name`, i.e. `ao1`, `UIO2` or `FF.3`.
    pub fn parse(name: &str) -> Option<Probe> {
        let (signal, bit) = match name.split_once('.') {
            Some((signal, bit)) => (signal, Some(bit.parse::<u8>().ok().filter(|&bit| bit < 8)?)),
            None => (name, None),
        };
        let signal = SIGNALS
            .iter()
            .find(|(_, known)| known.eq_ignore_ascii_case(signal))?
            .0;
        let probe = Probe { signal, bit };
        // Only bytes have bits.
        if bit.is_some() && probe.byte_kind() != Kind::Byte {
            return None;
        }
        Some(probe)
    }

    /// The names of all signals.
    #[cfg(test)]
    pub fn names() -> impl Iterator<Item = &'static str> {
        SIGNALS.iter().map(|(_, name)| *name)
    }

    /// How the signal is read, before a bit is taken from it.
    fn byte_kind(&self) -> Kind {
        match self.signal {
            Ao1 | Ao2 => Kind::Analog(2.56),
            Ai1 | Ai2 | Temp => Kind::Analog(5.0),
            Uio1 | Uio2 | Uio3 | Cp1 | Cp2 | J1 | J2 | Fan => Kind::Digital,
            Di1 | Do1 | Do2 | Fe | Ff => Kind::Byte,
        }
    }

    pub fn kind(&self) -> Kind {
        match self.bit {
            Some(_) => Kind::Digital,
            None => self.byte_kind(),
        }
    }

    /// The probe's value on `bus` right now, in the unit of its [`Kind`].
    ///
    /// Everything probed is on the bus, so this is the same on both designs
    /// of the board.
    pub fn read(&self, bus: &Bus) -> f32 {
        let board = bus.board();
        let flag = |flag: DASR| board.dasr().contains(flag) as u8 as f32;
        let value = match self.signal {
            Ao1 => board.analog_outputs()[0],
            Ao2 => board.analog_outputs()[1],
            Ai1 => board.analog_inputs()[0],
            Ai2 => board.analog_inputs()[1],
            Temp => *board.temp(),
            Uio1 => flag(DASR::UIO_1),
            Uio2 => flag(DASR::UIO_2),
            Uio3 => flag(DASR::UIO_3),
            Cp1 => flag(DASR::COMP_DAC1),
            Cp2 => flag(DASR::COMP_DAC2),
            J1 => flag(DASR::J1),
            J2 => flag(DASR::J2),
            Fan => flag(DASR::FAN),
            Di1 => *board.digital_input1() as f32,
            Do1 => *board.digital_output1() as f32,
            Do2 => *board.digital_output2() as f32,
            Fe => bus.output_fe() as f32,
            Ff => bus.output_ff() as f32,
        };
        match self.bit {
            Some(bit) => ((value as u8 >> bit) & 1) as f32,
            None => value,
        }
    }
}

impl fmt::Display for Probe {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = SIGNALS
            .iter()
            .find(|(signal, _)| *signal == self.signal)
            .expect("every signal has a name")
            .1;
        match self.bit {
            Some(bit) => write!(f, "{}.{}", name, bit),
            None => write!(f, "{}", name),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use emulator_2a_lib::{
        compiler::Translator,
        machine::{Machine, MachineConfig},
        parser::AsmParser,
    };

    #[test]
    fn probes_are_found_by_name_in_any_case() {
        assert_eq!(Probe::parse("ao1"), Some(Probe::AO1));
        assert_eq!(Probe::parse("UIO2").unwrap().kind(), Kind::Digital);
        assert_eq!(Probe::parse("ai1").unwrap().kind(), Kind::Analog(5.0));
        assert_eq!(Probe::parse("FF").unwrap().kind(), Kind::Byte);
        assert_eq!(Probe::parse("ff.3").unwrap().kind(), Kind::Digital);
        assert_eq!(Probe::parse("ff.3").unwrap().to_string(), "FF.3");
        assert_eq!(Probe::parse("AO3"), None);
        assert_eq!(Probe::parse("FF.8"), None);
        assert_eq!(Probe::parse("UIO1.0"), None, "only bytes have bits");
        assert_eq!(Probe::parse("AO1.0"), None);
    }

    #[test]
    fn every_name_can_be_probed() {
        for name in Probe::names() {
            assert_eq!(Probe::parse(name).unwrap().to_string(), name);
        }
    }

    #[test]
    fn probes_read_the_machine() {
        let program = "#! mrasm\n    LD R0, 200\n    ST (0xF0), R0\nLOOP:\n    JR LOOP\n";
        let bytecode = Translator::compile(&AsmParser::parse(program).unwrap());
        let config = MachineConfig {
            analog_input1: 3.5,
            digital_input1: 0b1010_0000,
            universal_input_output2: true,
            ..Default::default()
        };
        let mut machine = Machine::new_with_program(config, bytecode);
        for _ in 0..100 {
            machine.trigger_key_clock();
        }
        let read = |name: &str, machine: &Machine| Probe::parse(name).unwrap().read(machine.bus());
        assert_eq!(read("AO1", &machine), 2.0);
        assert_eq!(read("DO1", &machine), 200.0);
        assert_eq!(read("AI1", &machine), 3.5);
        assert_eq!(read("UIO2", &machine), 1.0);
        assert_eq!(read("UIO1", &machine), 0.0);
        assert_eq!(read("DI1", &machine), 160.0);
        assert_eq!(read("DI1.7", &machine), 1.0);
        assert_eq!(read("DI1.6", &machine), 0.0);
    }
}
