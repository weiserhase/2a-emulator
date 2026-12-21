//! The 25 bit microprogram word of the Minirechner 2i.
//!
//! The layout follows the MR2i `cpu` and `control` sheets and the 2i manual:
//!
//! ```text
//!  24 23 | 22 .. 18 | 17    16    | 15 .. 13 | 12 .. 9 | 8     7     | 6      5      | 4 .. 1 | 0
//!  MAC   | NA       | BUSWR BUSEN | MRGAA    | MRGAB   | MRGWS MRGWE | MALUIA MALUIB | MALUS  | MCHFLG
//! ```
//!
//! It is the Minirechner 2a word without `MRGAA3`, `MAC2` and `MAC3`, with
//! everything above bit 15 shifted down by one.
//!
//! The mnemonics are those of the original 2i emulator by Klemens Schölhorn
//! (<https://github.com/klemens/2i-emulator>, GPL-3.0-or-later), which this
//! module is ported from.
use std::fmt;

use crate::machine::AluSelect;

/// One word of the microprogram RAM of the Minirechner 2i.
///
/// ```
/// # use emulator_2a_lib::machine::mr2i::Mr2iWord;
/// // R0 = R0 + 6; JMP 00001
/// let word = Mr2iWord::new(0b00_00001_00_000_0110_01_01_0100_0).unwrap();
/// assert_eq!(word.register_address_a(), 0);
/// assert_eq!(word.constant(), 6);
/// assert_eq!(word.to_mnemonic(Some(0)), "R0 = R0 + 6");
/// ```
#[derive(Copy, Clone, Default, PartialEq, Eq, Hash)]
pub struct Mr2iWord(u32);

/// A word with bits above bit 24 set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WordTooLarge(pub u32);

impl fmt::Display for WordTooLarge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "0b{:b} has more than the 25 bits of a 2i microprogram word",
            self.0
        )
    }
}

impl std::error::Error for WordTooLarge {}

impl Mr2iWord {
    /// Number of bits in a word.
    pub const BITS: u32 = 25;
    /// The word the microprogram register holds during a reset: all zeros.
    pub const EMPTY: Mr2iWord = Mr2iWord(0);

    /// Create a word from its 25 bits.
    pub const fn new(bits: u32) -> Result<Self, WordTooLarge> {
        if bits >> Self::BITS != 0 {
            Err(WordTooLarge(bits))
        } else {
            Ok(Mr2iWord(bits))
        }
    }

    /// A word that does nothing and jumps to `address`, i.e. loops there when
    /// stored at `address`. Unused addresses of a program are filled with
    /// these, like mcontrol's `ipg write` does by default (`-LOOP`).
    pub const fn looping(address: u8) -> Self {
        Mr2iWord(((address & 0b11111) as u32) << 18)
    }

    /// The 25 bits of the word.
    pub const fn bits(&self) -> u32 {
        self.0
    }

    const fn bit(&self, position: u32) -> bool {
        self.0 >> position & 1 == 1
    }

    const fn field(&self, position: u32, width: u32) -> u8 {
        (self.0 >> position & ((1 << width) - 1)) as u8
    }

    /// `MCHFLG`: load the flag register from the ALU.
    pub const fn mchflg(&self) -> bool {
        self.bit(0)
    }

    /// `MALUS3..0`: the ALU function.
    pub fn alu_select(&self) -> AluSelect {
        <AluSelect as enum_primitive::FromPrimitive>::from_u8(self.field(1, 4))
            .expect("BUG: every 4 bit value is an ALU function")
    }

    /// `MALUS3..0` as a number.
    pub const fn alu_function(&self) -> u8 {
        self.field(1, 4)
    }

    /// Does the result of the ALU function depend on input A? All but
    /// `ZERO` and the four functions that pass B do.
    pub const fn uses_alu_input_a(&self) -> bool {
        let function = self.alu_function();
        function != 0b0011 && function < 0b1100
    }

    /// `MALUIB`: ALU input B is the constant instead of a register.
    pub const fn maluib(&self) -> bool {
        self.bit(5)
    }

    /// `MALUIA`: ALU input A is the data bus instead of a register.
    pub const fn maluia(&self) -> bool {
        self.bit(6)
    }

    /// `MRGWE`: write the ALU result into a register.
    pub const fn mrgwe(&self) -> bool {
        self.bit(7)
    }

    /// `MRGWS`: write into the register at address B instead of A.
    pub const fn mrgws(&self) -> bool {
        self.bit(8)
    }

    /// `MRGAB2..0`: register address B.
    pub const fn register_address_b(&self) -> usize {
        self.field(9, 3) as usize
    }

    /// `MRGAB3..0` as the constant for ALU input B, sign extended from bit 3.
    pub const fn constant(&self) -> u8 {
        let c = self.field(9, 4);
        if c & 0b1000 != 0 {
            c | 0b1111_0000
        } else {
            c
        }
    }

    /// `MRGAA2..0`: register address A. This register also drives the
    /// address bus.
    pub const fn register_address_a(&self) -> usize {
        self.field(13, 3) as usize
    }

    /// `BUSEN`: access the bus.
    pub const fn busen(&self) -> bool {
        self.bit(16)
    }

    /// `BUSWR`: the bus access writes.
    pub const fn buswr(&self) -> bool {
        self.bit(17)
    }

    /// `NA4..0`: the next microprogram address.
    pub const fn next_address(&self) -> u8 {
        self.field(18, 5)
    }

    /// `MAC1..0`: the microprogram address control.
    pub const fn mac(&self) -> u8 {
        self.field(23, 2)
    }

    /// `MAC1`, `MAC0`, `NA0`: which signal becomes bit 0 of the next address.
    pub const fn condition(&self) -> u8 {
        self.mac() << 1 | (self.next_address() & 1)
    }

    /// The register the ALU result is written to, if `MRGWE` is set.
    pub const fn destination(&self) -> usize {
        if self.mrgws() {
            self.register_address_b()
        } else {
            self.register_address_a()
        }
    }

    /// The word, grouped into its fields as in the 2i manual:
    /// `MAC NA | BUSWR BUSEN | MRGAA MRGAB MRGWS MRGWE | MALUIA MALUIB MALUS | MCHFLG`.
    pub fn to_grouped_string(&self) -> String {
        format!(
            "{:02b} {:05b} | {}{} | {:03b} {:04b} {}{} | {}{} {:04b} | {}",
            self.mac(),
            self.next_address(),
            self.buswr() as u8,
            self.busen() as u8,
            self.register_address_a(),
            self.field(9, 4),
            self.mrgws() as u8,
            self.mrgwe() as u8,
            self.maluia() as u8,
            self.maluib() as u8,
            self.alu_function(),
            self.mchflg() as u8
        )
    }

    /// A textual representation of the word.
    ///
    /// `address`, the address of the word in the program, simplifies
    /// the result: a jump to the following address is left out, and a jump
    /// to itself is shown as `LOOP`.
    pub fn to_mnemonic(&self, address: Option<usize>) -> String {
        let a = if self.maluia() {
            format!("(R{})", self.register_address_a())
        } else {
            format!("R{}", self.register_address_a())
        };
        let b = if self.maluib() {
            format!("{:X}", self.constant())
        } else {
            format!("R{}", self.register_address_b())
        };
        let result = match self.alu_function() {
            0b0000 if a == b => format!("{} << 1; HLDC", a),
            0b0000 => format!("{} + {}; HLDC", a, b),
            0b0001 => a,
            0b0010 if a == b => format!("¬{}", a),
            0b0010 => format!("{} NOR {}", a, b),
            0b0011 => "0".to_string(),
            0b0100 if a == b => format!("{} << 1", a),
            0b0100 => format!("{} + {}", a, b),
            0b0101 if a == b => format!("({} << 1) + 1", a),
            0b0101 => format!("{} + {} + 1", a, b),
            0b0110 if a == b => format!("({} << 1) + C", a),
            0b0110 => format!("{} + {} + C", a, b),
            0b0111 if a == b => format!("({} << 1) + ¬C", a),
            0b0111 => format!("{} + {} + ¬C", a, b),
            0b1000 => format!("{} >> 1", a),
            0b1001 => format!("{} R> 1", a),
            0b1010 => format!("{} C> 1", a),
            0b1011 => format!("{} ?> 1", a),
            0b1100 => b,
            0b1101 => format!("{}; SETC", b),
            0b1110 => format!("{}; HLDC", b),
            _ => format!("{}; INVC", b),
        };
        let output = if self.busen() && self.buswr() {
            if self.mrgwe() {
                format!(
                    "(R{}),R{} = ",
                    self.register_address_a(),
                    self.destination()
                )
            } else {
                format!("(R{}) = ", self.register_address_a())
            }
        } else if self.mrgwe() {
            format!("R{} = ", self.destination())
        } else {
            "TEST ".to_string()
        };
        let next = self.next_address();
        let base = next >> 1;
        let address_control = if self.mac() == 0 && address.map(|a| a + 1) == Some(next as usize) {
            String::new()
        } else if self.mac() == 0 && address == Some(next as usize) {
            "; LOOP".to_string()
        } else {
            match self.condition() {
                0b000 | 0b001 => format!("; JMP {:05b}", next),
                0b010 => format!("; INTA {:04b}I", base),
                0b011 => format!("; CF {:04b}C", base),
                0b100 => format!("; CO {:04b}C", base),
                0b101 => format!("; ZO {:04b}Z", base),
                0b110 => format!("; NO {:04b}N", base),
                _ => format!("; INTB {:04b}I", base),
            }
        };
        let change_flags = if self.mchflg() { "; CHFL" } else { "" };
        // Everything but NA and MCHFLG zero, and NA0 not part of a condition
        let nop = self.0 & 0b0000000111111111111111110 == 0
            && (self.mac() == 0b00 || self.condition() == 0b010 || self.condition() == 0b111);
        if nop {
            format!("NOP{}{}", address_control, change_flags)
        } else {
            format!("{}{}{}{}", output, result, address_control, change_flags)
        }
    }
}

impl fmt::Debug for Mr2iWord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Mr2iWord({:025b})", self.0)
    }
}

impl fmt::Display for Mr2iWord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.to_grouped_string())
    }
}

#[cfg(test)]
#[allow(clippy::unusual_byte_groupings)]
mod tests {
    use super::*;

    fn w(bits: u32) -> Mr2iWord {
        Mr2iWord::new(bits).unwrap()
    }

    #[test]
    fn rejects_more_than_25_bits() {
        assert_eq!(Mr2iWord::new(1 << 25), Err(WordTooLarge(1 << 25)));
        assert!(Mr2iWord::new((1 << 25) - 1).is_ok());
    }

    #[test]
    fn fields() {
        // R0 = FC
        let word = w(0b00_00001_00_000_1100_01_01_0001_0);
        assert!(!word.mchflg());
        assert_eq!(word.alu_function(), 0b0001);
        assert!(word.maluib());
        assert!(!word.maluia());
        assert!(word.mrgwe());
        assert!(!word.mrgws());
        assert_eq!(word.constant(), 0b1111_1100);
        assert_eq!(word.register_address_b(), 0b100);
        assert_eq!(word.register_address_a(), 0b000);
        assert!(!word.busen());
        assert!(!word.buswr());
        assert_eq!(word.next_address(), 0b00001);
        assert_eq!(word.mac(), 0b00);

        // R2 = (R0)
        let word = w(0b00_00010_01_000_0010_11_10_0000_0);
        assert_eq!(word.alu_function(), 0b0000);
        assert!(!word.maluib());
        assert!(word.maluia());
        assert!(word.mrgwe());
        assert!(word.mrgws());
        assert_eq!(word.constant(), 0b0000_0010);
        assert_eq!(word.register_address_b(), 0b010);
        assert_eq!(word.destination(), 0b010);
        assert!(word.busen());
        assert!(!word.buswr());
        assert_eq!(word.next_address(), 0b00010);
    }

    #[test]
    fn looping() {
        assert_eq!(Mr2iWord::looping(0), w(0));
        assert_eq!(Mr2iWord::looping(1), w(0b00_00001_000000000000000000));
        assert_eq!(Mr2iWord::looping(31), w(0b00_11111_000000000000000000));
    }

    #[test]
    fn grouped() {
        assert_eq!(
            w(0b00_01000_00_000_1111_01_01_0100_0).to_grouped_string(),
            "00 01000 | 00 | 000 1111 01 | 01 0100 | 0"
        );
    }

    /// The test cases of the original 2i emulator.
    #[test]
    fn mnemonics() {
        let cases = [
            (0b00_00001_00_000_0000_00_00_0000_0, "NOP", Some(0)),
            (0b00_00011_00_000_0000_00_00_0000_0, "NOP", Some(2)),
            (0b00_00000_00_000_0000_00_00_0000_0, "NOP; LOOP", Some(0)),
            (0b00_00010_00_000_0000_00_00_0000_0, "NOP; LOOP", Some(2)),
            (0b00_00000_00_000_0000_00_00_0000_0, "NOP; JMP 00000", None),
            (0b01_00000_00_000_0000_00_00_0000_0, "NOP; INTA 0000I", None),
            (0b11_00001_00_000_0000_00_00_0000_0, "NOP; INTB 0000I", None),
            (0b00_00001_00_000_0000_00_00_0000_1, "NOP; CHFL", Some(0)),
            (
                0b00_00001_00_000_1111_01_01_0000_0,
                "R0 = R0 + FF; HLDC",
                Some(0),
            ),
            (
                0b00_00001_00_000_0001_01_00_0000_0,
                "R0 = R0 + R1; HLDC",
                Some(0),
            ),
            (
                0b00_00001_00_000_0000_01_00_0000_0,
                "R0 = R0 << 1; HLDC",
                Some(0),
            ),
            (0b00_00001_00_000_0000_00_00_0001_0, "TEST R0", Some(0)),
            (0b00_00001_01_000_0000_01_10_0001_0, "R0 = (R0)", Some(0)),
            (
                0b01_00010_00_000_0000_00_00_0001_0,
                "TEST R0; INTA 0001I",
                None,
            ),
            (
                0b01_00101_00_000_0000_00_00_0001_0,
                "TEST R0; CF 0010C",
                None,
            ),
            (
                0b10_00110_00_000_0000_00_00_0001_0,
                "TEST R0; CO 0011C",
                None,
            ),
            (
                0b10_01001_00_000_0000_00_00_0001_0,
                "TEST R0; ZO 0100Z",
                None,
            ),
            (
                0b11_01010_00_000_0000_00_00_0001_0,
                "TEST R0; NO 0101N",
                None,
            ),
            (
                0b11_01101_00_000_0000_00_00_0001_0,
                "TEST R0; INTB 0110I",
                None,
            ),
            (
                0b00_00001_00_000_1111_01_01_0010_0,
                "R0 = R0 NOR FF",
                Some(0),
            ),
            (0b00_00001_00_000_0000_01_00_0010_0, "R0 = ¬R0", Some(0)),
            (0b00_00001_00_010_0000_01_00_0011_0, "R2 = 0", Some(0)),
            (0b00_00001_00_000_1111_01_01_0100_0, "R0 = R0 + FF", Some(0)),
            (0b00_00001_00_000_0001_01_00_0100_0, "R0 = R0 + R1", Some(0)),
            (0b00_00001_00_000_0000_01_00_0100_0, "R0 = R0 << 1", Some(0)),
            (
                0b00_00001_00_000_1111_01_01_0101_0,
                "R0 = R0 + FF + 1",
                Some(0),
            ),
            (
                0b00_00001_00_000_0000_01_00_0101_0,
                "R0 = (R0 << 1) + 1",
                Some(0),
            ),
            (
                0b00_00001_00_000_1111_01_01_0110_0,
                "R0 = R0 + FF + C",
                Some(0),
            ),
            (
                0b00_00001_00_000_0000_01_00_0110_0,
                "R0 = (R0 << 1) + C",
                Some(0),
            ),
            (
                0b00_00001_00_000_1111_01_01_0111_0,
                "R0 = R0 + FF + ¬C",
                Some(0),
            ),
            (
                0b00_00001_00_000_0000_01_00_0111_0,
                "R0 = (R0 << 1) + ¬C",
                Some(0),
            ),
            (0b00_00001_00_000_1111_01_01_1000_0, "R0 = R0 >> 1", Some(0)),
            (0b00_00001_00_000_1111_01_01_1001_0, "R0 = R0 R> 1", Some(0)),
            (0b00_00001_00_000_1111_01_01_1010_0, "R0 = R0 C> 1", Some(0)),
            (0b00_00001_00_000_1111_01_01_1011_0, "R0 = R0 ?> 1", Some(0)),
            (0b00_00001_00_000_1100_01_01_1100_0, "R0 = FC", Some(0)),
            (
                0b00_00000_00_000_1100_01_01_1100_0,
                "R0 = FC; JMP 00000",
                None,
            ),
            (
                0b00_00000_00_000_1100_01_01_1100_0,
                "R0 = FC; LOOP",
                Some(0),
            ),
            (
                0b00_00000_00_000_1100_01_01_1100_0,
                "R0 = FC; JMP 00000",
                Some(1),
            ),
            (0b00_00001_11_001_0010_00_00_1100_0, "(R1) = R2", Some(0)),
            (0b00_00001_11_001_0011_01_01_1100_0, "(R1),R1 = 3", Some(0)),
            (
                0b00_00001_00_000_1100_01_01_1101_0,
                "R0 = FC; SETC",
                Some(0),
            ),
            (
                0b00_00001_00_000_1100_01_01_1110_0,
                "R0 = FC; HLDC",
                Some(0),
            ),
            (
                0b00_00001_00_000_1100_01_01_1111_0,
                "R0 = FC; INVC",
                Some(0),
            ),
            (
                0b00_00000_00_000_1100_01_01_1111_1,
                "R0 = FC; INVC; JMP 00000; CHFL",
                None,
            ),
        ];
        for &(bits, mnemonic, address) in cases.iter() {
            assert_eq!(w(bits).to_mnemonic(address), mnemonic, "{:025b}", bits);
        }
    }
}
