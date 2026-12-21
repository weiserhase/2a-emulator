//! Microprogram files of the Minirechner 2i (`.2i`).
//!
//! One word per line, written as its 25 bits in the order of the 2i manual's
//! program table (`MAC NA | BUSWR BUSEN | MRGAA MRGAB MRGWS MRGWE | MALUIA
//! MALUIB MALUS | MCHFLG`). Every character but `0`, `1` and `:` is ignored
//! inside a word and can be used for formatting. Everything after `#` is a
//! comment.
//!
//! A word can be prefixed with its address, five bits followed by `:`. Words
//! without an address go to the address after the previous word. Addresses
//! must be increasing. An address without a word (`01011:`) only marks the
//! address as unused. Unused addresses get a word that loops there, like
//! mcontrol's `ipg write` does by default.
//!
//! ```text
//! # The answer to everything: (FE) = 42
//! 00000: 00 00001 | 00 | 000 0101 01 | 01 1100 | 0
//! 00001: 11 00010 | 00 | 000 0000 01 | 00 0100 | 0
//! ```
//!
//! The format is the one of the original 2i emulator by Klemens Schölhorn
//! (<https://github.com/klemens/2i-emulator>), with one difference: a word
//! must have exactly 25 bits, so that a missing or extra bit is an error
//! instead of a silently shifted word. The original stores the word 0 for an
//! address without a word.
use thiserror::Error;

use std::str::FromStr;

use super::Mr2iWord;

/// Number of words in the microprogram RAM of the Minirechner 2i.
pub const WORDS: usize = 32;

/// A syntax error in a `.2i` file.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("Line {line}: {kind}")]
pub struct Mr2iParseError {
    /// The line, counted from 1.
    pub line: usize,
    pub kind: Mr2iParseErrorKind,
}

/// What is wrong in a line of a `.2i` file.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum Mr2iParseErrorKind {
    #[error("the address before ':' must be five bits, like '00101:'")]
    InvalidAddress,
    #[error("a word needs exactly 25 bits, this one has {0}")]
    WrongBitCount(usize),
    #[error("address {0:05b} comes after a word at a higher or the same address")]
    DecreasingAddress(usize),
    #[error("the program has more than 32 words")]
    TooManyWords,
}

/// A microprogram for the Minirechner 2i: all 32 words of the microprogram
/// RAM.
///
/// ```
/// # use emulator_2a_lib::machine::mr2i::{Mr2iProgram, Mr2iWord};
/// let program: Mr2iProgram = "
///     00000: 00 00001 | 00 | 000 1100 01 | 01 1100 | 0  # R0 = FC
/// ".parse().unwrap();
/// assert_eq!(program.words()[0].to_mnemonic(Some(0)), "R0 = FC");
/// // Unused words loop
/// assert_eq!(program.words()[5], Mr2iWord::looping(5));
/// assert!(program.is_defined(0));
/// assert!(!program.is_defined(5));
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mr2iProgram {
    words: [Mr2iWord; WORDS],
    defined: [bool; WORDS],
}

impl Mr2iProgram {
    /// A program of looping words only, the content after mcontrol's
    /// `ipg write` of an empty file.
    pub fn looping() -> Self {
        let mut words = [Mr2iWord::EMPTY; WORDS];
        for (address, word) in words.iter_mut().enumerate() {
            *word = Mr2iWord::looping(address as u8);
        }
        Mr2iProgram {
            words,
            defined: [false; WORDS],
        }
    }

    /// Create a program from all 32 words. Every word counts as defined.
    pub const fn from_words(words: [Mr2iWord; WORDS]) -> Self {
        Mr2iProgram {
            words,
            defined: [true; WORDS],
        }
    }

    /// All 32 words, the unused ones looping.
    pub const fn words(&self) -> &[Mr2iWord; WORDS] {
        &self.words
    }

    /// Was the word at `address` given in the file, rather than filled in?
    pub fn is_defined(&self, address: usize) -> bool {
        self.defined.get(address).copied().unwrap_or(false)
    }

    /// The words given in the file, with their addresses.
    pub fn defined_words(&self) -> impl Iterator<Item = (usize, Mr2iWord)> + '_ {
        self.words
            .iter()
            .enumerate()
            .filter(move |(address, _)| self.defined[*address])
            .map(|(address, word)| (address, *word))
    }
}

impl Default for Mr2iProgram {
    fn default() -> Self {
        Mr2iProgram::looping()
    }
}

/// The value of the binary digits in `text`, ignoring everything else, and
/// their number.
fn binary_digits(text: &str) -> (u64, usize) {
    text.chars().fold((0, 0), |(value, count), c| match c {
        '0' => (value << 1, count + 1),
        '1' => (value << 1 | 1, count + 1),
        _ => (value, count),
    })
}

impl FromStr for Mr2iProgram {
    type Err = Mr2iParseError;

    fn from_str(source: &str) -> Result<Self, Self::Err> {
        let mut program = Mr2iProgram::looping();
        // The lowest address the next word may have
        let mut next = 0;
        for (index, line) in source.lines().enumerate() {
            let error = |kind| Mr2iParseError {
                line: index + 1,
                kind,
            };
            let line = match line.find('#') {
                Some(start) => &line[..start],
                None => line,
            }
            .trim();
            if line.is_empty() {
                continue;
            }
            let (address, word, explicit) = match line.split_once(':') {
                Some((address, word)) => {
                    let address = address.trim();
                    if address.len() != 5 || !address.chars().all(|c| c == '0' || c == '1') {
                        return Err(error(Mr2iParseErrorKind::InvalidAddress));
                    }
                    let address = binary_digits(address).0 as usize;
                    if address < next {
                        return Err(error(Mr2iParseErrorKind::DecreasingAddress(address)));
                    }
                    (address, word, true)
                }
                None => (next, line, false),
            };
            if word.contains(':') {
                return Err(error(Mr2iParseErrorKind::InvalidAddress));
            }
            if address >= WORDS {
                return Err(error(Mr2iParseErrorKind::TooManyWords));
            }
            let (bits, count) = binary_digits(word);
            if explicit && count == 0 {
                // A placeholder for an unused address
                next = address + 1;
                continue;
            }
            if count != Mr2iWord::BITS as usize {
                return Err(error(Mr2iParseErrorKind::WrongBitCount(count)));
            }
            program.words[address] =
                Mr2iWord::new(bits as u32).expect("BUG: 25 digits fit into a word");
            program.defined[address] = true;
            next = address + 1;
        }
        Ok(program)
    }
}

#[cfg(test)]
#[allow(clippy::unusual_byte_groupings)]
mod tests {
    use super::*;

    fn w(bits: u32) -> Mr2iWord {
        Mr2iWord::new(bits).unwrap()
    }

    fn kind(source: &str) -> Mr2iParseErrorKind {
        source.parse::<Mr2iProgram>().unwrap_err().kind
    }

    #[test]
    fn parses_addresses_comments_and_formatting() {
        let program: Mr2iProgram = "\
            # Simple program\n\
            \n\
            00000: 00 00001 000000000000000000 # first word\n\
                   00 00011 000000000000000000# second word\n\
            00011: 00 11111 000000000000000000\n\
                   00 00000 000000000000000000\n\
            11111 : 00 00011 | 00 | 000 1111 01 | 01 0100 | 0\n\
        "
        .parse()
        .unwrap();
        let defined: Vec<_> = program.defined_words().collect();
        assert_eq!(
            defined,
            vec![
                (0, w(0b00_00001_000000000000000000)),
                (1, w(0b00_00011_000000000000000000)),
                (3, w(0b00_11111_000000000000000000)),
                (4, w(0b00_00000_000000000000000000)),
                (31, w(0b00_00011_000001111010101000)),
            ]
        );
        assert_eq!(program.words()[2], Mr2iWord::looping(2));
        assert_eq!(program.words()[30], Mr2iWord::looping(30));
    }

    #[test]
    fn rejects_an_address_with_spaces() {
        assert_eq!(
            kind("0 0 0 0 0: 00 00001 000000000000000000"),
            Mr2iParseErrorKind::InvalidAddress
        );
    }

    #[test]
    fn rejects_decreasing_addresses() {
        assert_eq!(
            kind("00001: 00 00000 000000000000000000\n00000: 00 00001 000000000000000000"),
            Mr2iParseErrorKind::DecreasingAddress(0)
        );
        assert_eq!(
            kind("00001: 00 00000 000000000000000000\n00001: 00 00001 000000000000000000"),
            Mr2iParseErrorKind::DecreasingAddress(1)
        );
    }

    #[test]
    fn rejects_more_than_32_words() {
        assert_eq!(
            kind("11111: 00 00000 000000000000000000\n00 00000 000000000000000000"),
            Mr2iParseErrorKind::TooManyWords
        );
    }

    #[test]
    fn rejects_words_with_a_wrong_number_of_bits() {
        assert_eq!(
            kind("00 00000 00000000000000000"),
            Mr2iParseErrorKind::WrongBitCount(24)
        );
        assert_eq!(
            kind("00 00000 0000000000000000000"),
            Mr2iParseErrorKind::WrongBitCount(26)
        );
        assert_eq!(kind("hello"), Mr2iParseErrorKind::WrongBitCount(0));
    }

    #[test]
    fn an_address_without_a_word_is_unused() {
        let program: Mr2iProgram = "\
            00000: 00 00000 00 000 0000 01 01 1100 0
            00001:
            00010: 00 00000 00 000 0000 01 01 1100 0
            00011:   # nothing here
        "
        .parse()
        .unwrap();
        assert_eq!(
            program.defined_words().map(|(a, _)| a).collect::<Vec<_>>(),
            [0, 2]
        );
        assert_eq!(program.words()[1], Mr2iWord::looping(1));
        // It still takes its place in the order
        assert_eq!(
            kind("00010:\n00001: 00 00000 00 000 0000 01 01 1100 0"),
            Mr2iParseErrorKind::DecreasingAddress(1)
        );
    }

    #[test]
    fn reports_the_line() {
        let error = "\n# comment\n00 00000 0000\n"
            .parse::<Mr2iProgram>()
            .unwrap_err();
        assert_eq!(error.line, 3);
    }

    #[test]
    fn an_empty_file_loops_everywhere() {
        assert_eq!("".parse::<Mr2iProgram>().unwrap(), Mr2iProgram::looping());
    }
}
