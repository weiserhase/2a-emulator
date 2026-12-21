//! Microprogram files for [`super::Minirechner::write_microprogram`].
//!
//! One microprogram word per line, optionally prefixed with its address:
//!
//! ```text
//! ; comments start with ';' or '#'
//! 0b0011_0011_1000_0000_0000_0001_1000     ; address 0
//! 0x0339_0018                              ; address 1
//! 16: 0b0000.1000.1000.1011.1110.1010.1000 ; address 16
//! 0b0000_1001_0110_1010_1000_0000_0001_1000 ; address 17
//! ```
//!
//! Numbers are binary (`0b`), hexadecimal (`0x`) or decimal, and may contain
//! `_` or `.` as separators. The bits are the microprogram word as the
//! emulator defines it (`Word`), from `MAC3` down to `MCHFLG`. Addresses
//! without a word keep whatever the microprogram RAM holds, in particular the
//! instruction set version in the last word, which mcontrol reads on `INIT`.
use thiserror::Error;

use std::{collections::BTreeMap, iter::FromIterator, str::FromStr};

/// Addresses of the microprogram RAM of the Minirechner 2a.
pub const ADDRESSES: usize = 512;

/// A syntax error in a microprogram file.
#[derive(Debug, Error, PartialEq, Eq)]
#[error("Microprogram line {line}: {message}")]
pub struct MicroprogramError {
    pub line: usize,
    pub message: String,
}

/// Microprogram words by address.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Microprogram {
    words: BTreeMap<u16, u32>,
}

impl Microprogram {
    /// All words, ordered by address.
    pub fn words(&self) -> &BTreeMap<u16, u32> {
        &self.words
    }
    /// The words as runs of consecutive addresses: `(first address, words)`.
    pub fn runs(&self) -> Vec<(u16, Vec<u32>)> {
        let mut runs: Vec<(u16, Vec<u32>)> = vec![];
        for (&address, &word) in &self.words {
            match runs.last_mut() {
                Some((start, words))
                    if usize::from(*start) + words.len() == usize::from(address) =>
                {
                    words.push(word)
                }
                _ => runs.push((address, vec![word])),
            }
        }
        runs
    }
}

impl FromIterator<(u16, u32)> for Microprogram {
    /// Words by address. A later word replaces an earlier one at the same
    /// address.
    fn from_iter<I: IntoIterator<Item = (u16, u32)>>(words: I) -> Self {
        Microprogram {
            words: words.into_iter().collect(),
        }
    }
}

impl FromStr for Microprogram {
    type Err = MicroprogramError;

    fn from_str(source: &str) -> Result<Self, Self::Err> {
        let mut words = BTreeMap::new();
        let mut next = 0usize;
        for (index, line) in source.lines().enumerate() {
            let error = |message: String| MicroprogramError {
                line: index + 1,
                message,
            };
            let line = line.split([';', '#']).next().unwrap_or_default().trim();
            if line.is_empty() {
                continue;
            }
            let (address, value) = match line.split_once(':') {
                Some((address, value)) => {
                    let address = parse_number(address.trim())
                        .ok_or_else(|| error(format!("invalid address '{}'", address.trim())))?;
                    (address as usize, value.trim())
                }
                None => (next, line),
            };
            if address >= ADDRESSES {
                return Err(error(format!(
                    "address {} is outside the microprogram RAM (0 to {})",
                    address,
                    ADDRESSES - 1
                )));
            }
            let word =
                parse_number(value).ok_or_else(|| error(format!("invalid word '{}'", value)))?;
            if words.insert(address as u16, word).is_some() {
                return Err(error(format!("address {} is given twice", address)));
            }
            next = address + 1;
        }
        Ok(Microprogram { words })
    }
}

/// Parse `0b...`, `0x...` or a decimal number, ignoring `_` and `.`.
fn parse_number(text: &str) -> Option<u32> {
    let digits: String = text.chars().filter(|c| *c != '_' && *c != '.').collect();
    let lower = digits.to_ascii_lowercase();
    if let Some(bin) = lower.strip_prefix("0b") {
        u32::from_str_radix(bin, 2).ok()
    } else if let Some(hex) = lower.strip_prefix("0x") {
        u32::from_str_radix(hex, 16).ok()
    } else {
        lower.parse().ok()
    }
}
