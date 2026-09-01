//! The four input registers, as a value.
//!
//! [`Machine`] has a `set_input_fc`/`fd`/`fe`/`ff` method each, which is fine
//! when the register is known at the call site and useless when it is not.
//! [`InputRegister`] is the missing value, and [`Machine::set_input`] the
//! missing method — the same gap [`UioPin`](super::UioPin) fills for the
//! universal I/O pins.
//!
//! It also makes *ranges* of registers expressible. A program that takes two
//! 16-bit arguments puts one in `FC`/`FD` and the other in `FE`/`FF`, and a
//! caller needs to be able to say which.

use super::Machine;

/// One of the four input registers, `0xFC` to `0xFF`.
///
/// These are the machine's main data input: a program reads them, and nothing
/// but the outside world writes them. Note the addresses are shared with the
/// two *output* registers, which are a separate, write-only pair — reading
/// `0xFE` gives the input register, never what the program last wrote there.
///
/// ```
/// # use emulator_2a_lib::machine::InputRegister;
/// assert_eq!(InputRegister::Fc.address(), 0xFC);
/// assert_eq!(InputRegister::Fc.next(), Some(InputRegister::Fd));
/// assert_eq!(InputRegister::Ff.next(), None);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum InputRegister {
    Fc,
    Fd,
    Fe,
    Ff,
}

impl InputRegister {
    /// All four registers, in address order.
    pub const ALL: [InputRegister; 4] = [
        InputRegister::Fc,
        InputRegister::Fd,
        InputRegister::Fe,
        InputRegister::Ff,
    ];

    /// The bus address this register lives at, `0xFC` to `0xFF`.
    pub const fn address(self) -> u8 {
        match self {
            InputRegister::Fc => 0xFC,
            InputRegister::Fd => 0xFD,
            InputRegister::Fe => 0xFE,
            InputRegister::Ff => 0xFF,
        }
    }

    /// The zero-based index of this register, i.e. `Fc` is `0`.
    pub const fn index(self) -> usize {
        (self.address() - 0xFC) as usize
    }

    /// The register with the given zero-based index, or [`None`] past `Ff`.
    pub const fn from_index(index: usize) -> Option<Self> {
        match index {
            0 => Some(InputRegister::Fc),
            1 => Some(InputRegister::Fd),
            2 => Some(InputRegister::Fe),
            3 => Some(InputRegister::Ff),
            _ => None,
        }
    }

    /// The register at `address`, or [`None`] if that is not an input register.
    pub const fn from_address(address: u8) -> Option<Self> {
        if address < 0xFC {
            None
        } else {
            InputRegister::from_index((address - 0xFC) as usize)
        }
    }

    /// The next register up, or [`None`] at `Ff`.
    ///
    /// This is what makes a multi-byte value expressible: give the register the
    /// first byte goes in, and walk upwards from there.
    pub const fn next(self) -> Option<Self> {
        InputRegister::from_index(self.index() + 1)
    }

    /// How many registers there are from this one to `Ff` inclusive.
    pub const fn remaining(self) -> usize {
        4 - self.index()
    }

    /// The register's name, i.e. `"FC"`.
    pub const fn name(self) -> &'static str {
        match self {
            InputRegister::Fc => "FC",
            InputRegister::Fd => "FD",
            InputRegister::Fe => "FE",
            InputRegister::Ff => "FF",
        }
    }
}

impl std::fmt::Display for InputRegister {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

impl Machine {
    /// Set the input register selected by `register`.
    ///
    /// The counterpart to the four `set_input_*` methods, for code that only
    /// knows which register it wants at run time.
    ///
    /// ```
    /// # use emulator_2a_lib::machine::{InputRegister, Machine, MachineConfig};
    /// let mut machine = Machine::new(MachineConfig::default());
    /// machine.set_input(InputRegister::Fd, 42);
    /// assert_eq!(machine.bus().read(0xFD), 42);
    /// ```
    pub fn set_input(&mut self, register: InputRegister, byte: u8) {
        match register {
            InputRegister::Fc => self.set_input_fc(byte),
            InputRegister::Fd => self.set_input_fd(byte),
            InputRegister::Fe => self.set_input_fe(byte),
            InputRegister::Ff => self.set_input_ff(byte),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::machine::MachineConfig;

    #[test]
    fn addresses_and_indices_agree() {
        for (index, register) in InputRegister::ALL.iter().enumerate() {
            assert_eq!(register.index(), index);
            assert_eq!(register.address(), 0xFC + index as u8);
            assert_eq!(InputRegister::from_index(index), Some(*register));
            assert_eq!(
                InputRegister::from_address(register.address()),
                Some(*register)
            );
        }
        assert_eq!(InputRegister::from_index(4), None);
        assert_eq!(InputRegister::from_address(0xFB), None);
        assert_eq!(InputRegister::from_address(0x00), None);
    }

    #[test]
    fn walking_upwards_stops_at_ff() {
        assert_eq!(InputRegister::Fc.next(), Some(InputRegister::Fd));
        assert_eq!(InputRegister::Fe.next(), Some(InputRegister::Ff));
        assert_eq!(InputRegister::Ff.next(), None);
        assert_eq!(InputRegister::Fc.remaining(), 4);
        assert_eq!(InputRegister::Fe.remaining(), 2);
        assert_eq!(InputRegister::Ff.remaining(), 1);
    }

    #[test]
    fn set_input_writes_the_named_register() {
        let mut machine = Machine::new(MachineConfig::default());
        for (index, register) in InputRegister::ALL.iter().enumerate() {
            machine.set_input(*register, index as u8 + 1);
        }
        for (index, register) in InputRegister::ALL.iter().enumerate() {
            assert_eq!(
                machine.bus().read(register.address()),
                index as u8 + 1,
                "{register} holds the wrong byte"
            );
        }
    }
}
