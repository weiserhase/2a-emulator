//! Types and Functions to aid the program.

use colored::Colorize;
use emulator_2a_lib::{
    compiler::{AssemblerWarning, ByteCode, Translator},
    parser::{Asm, AsmParser},
};

#[cfg(feature = "interactive-tui")]
use std::time::Duration;
use std::{fmt, fs::read_to_string, path::PathBuf};

use crate::error::Error;

#[cfg(feature = "interactive-tui")]
mod constants;

#[cfg(feature = "interactive-tui")]
pub use constants::*;

/// Loads and verifies the source file found at `path`.
/// This fails with an [`Error`] if the source code is not worthy, or if it has
/// warnings and `strict` is set. See [`AsmParser::parse`] and [`check_warnings`].
pub fn load_and_verify_source_file<P>(path: P, strict: bool) -> Result<(), Error>
where
    P: Into<PathBuf>,
{
    let path: PathBuf = path.into();
    let bytecode = Translator::compile(&read_asm_file(&path)?);
    check_warnings(&bytecode.warnings, strict)?;
    println!(
        "Source file {} is valid.",
        path.to_string_lossy().bright_green()
    );
    Ok(())
}

/// Fail with `warnings` if there are any and `strict` is set, print them
/// otherwise.
pub fn check_warnings(warnings: &[AssemblerWarning], strict: bool) -> Result<(), Error> {
    if strict && !warnings.is_empty() {
        let warnings = warnings.iter().map(ToString::to_string).collect();
        return Err(Error::StrictWarnings(warnings));
    }
    print_warnings(warnings);
    Ok(())
}

/// Print every warning on its own line to stderr.
pub fn print_warnings<W: fmt::Display>(warnings: &[W]) {
    for warning in warnings {
        eprintln!("{} {}", "warning:".bright_yellow().bold(), warning);
    }
}

/// Parse and compile `source`.
pub fn compile_source(source: &str) -> Result<ByteCode, Error> {
    Ok(Translator::compile(&AsmParser::parse(source)?))
}

/// Copy of [`Duration::checked_sub`]
// XXX: Remove once the above is stable.
#[cfg(feature = "interactive-tui")]
pub fn dur_sub(lhs: Duration, rhs: Duration) -> Duration {
    match lhs.checked_sub(rhs) {
        Some(res) => res,
        None => Duration::from_nanos(0),
    }
}

/// Read the given path to valid [`Asm`] or fail.
pub fn read_asm_file<P>(path: P) -> Result<Asm, Error>
where
    P: Into<PathBuf>,
{
    let content = read_to_string(path.into())?;
    AsmParser::parse(&content).map_err(Error::from)
}

/// Format a number using the suffixes `k`, `M`, `G` when useful.
#[cfg(feature = "interactive-tui")]
pub fn format_number(mut nr: f32) -> String {
    let mut suffix = "";
    if nr > 2_000_000_000.0 {
        nr /= 1_000_000_000.0;
        suffix = "G"
    } else if nr > 2_000_000.0 {
        nr /= 1_000_000.0;
        suffix = "M"
    } else if nr > 2_000.0 {
        nr /= 1_000.0;
        suffix = "k"
    }
    format!("{:.2}{}Hz", nr, suffix)
}
