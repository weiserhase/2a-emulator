//! What a run produced, and how it reads.
//!
//! Unlike [`RunExpectations::verify`](crate::runner::RunExpectations::verify),
//! which reports the first mismatch and stops, a testbench evaluates **every**
//! expectation and reports all of them. Four wrong expectations produce four
//! lines, so one run tells you everything that is wrong rather than one thing
//! at a time.

use std::{fmt, sync::Arc, time::Duration};

use colored::Colorize;

use crate::{
    compiler::AssemblerWarning,
    machine::{StepMode, SupervisionWarning, UioPin},
};

use super::{
    bench::{Defaults, Retention},
    case::TestCase,
    probe::{Assertion, Value},
    program::ProgramError,
    stop::StopReason,
    RunOutcome,
};

/// The verdict on a single expectation.
#[derive(Debug)]
#[non_exhaustive]
pub struct AssertionReport {
    /// What was checked, i.e. `"FF"`.
    pub label: String,
    /// What was expected, i.e. `"== 0x2A (42)"`.
    pub expectation: String,
    /// What was actually observed. [`None`] for a custom assertion, which
    /// reports through `message` instead.
    pub found: Option<Value>,
    /// Did it hold?
    pub passed: bool,
    /// More detail: which byte of a range differed, why a comparison could not
    /// be made, what a custom assertion had to say.
    pub message: Option<String>,
}

impl AssertionReport {
    fn write_to(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Pad to a column, but never let a long label or expectation run into
        // the next field — a report has to stay readable for the awkward ones
        // ("stack depth below 0xEF") too.
        write!(f, "        {:<10} ", self.label)?;
        write!(f, "expected {:<22} ", self.expectation)?;
        if let Some(found) = &self.found {
            write!(f, "found {}", found.to_string().red())?;
        }
        if let Some(message) = &self.message {
            if self.found.is_some() {
                f.write_str("  ")?;
            }
            write!(f, "{}", message.dimmed())?;
        }
        writeln!(f)
    }
}

/// The verdict on a single case.
#[derive(Debug)]
#[non_exhaustive]
pub struct CaseReport {
    /// The case's name.
    pub name: String,
    /// Why the case could not run at all: the program did not compile, or
    /// could not be read. A case that errored has failed.
    pub error: Option<Arc<ProgramError>>,
    /// How many cycles were emulated.
    pub cycles: usize,
    /// Why the run ended, if it ran.
    pub stop_reason: Option<StopReason>,
    /// How long the emulation took.
    pub duration: Duration,
    /// Every expectation, in the order it was declared, whether it held or not.
    pub assertions: Vec<AssertionReport>,
    /// The finished machine, if [`Retention`] kept it.
    pub outcome: Option<RunOutcome>,
    /// Diagnostics that are not failures but usually explain one.
    pub notes: Vec<String>,
    /// Problems the program assembled despite.
    pub assembler_warnings: Vec<AssemblerWarning>,
    /// Limits the program broke that only the emulator supervises.
    pub supervision_warnings: Vec<SupervisionWarning>,
    /// Whether cycles are clock edges or assembly instructions.
    pub step_mode: StepMode,
}

impl CaseReport {
    /// Did every expectation hold, and did the case run at all?
    pub fn passed(&self) -> bool {
        self.error.is_none() && self.assertions.iter().all(|assertion| assertion.passed)
    }

    /// Every expectation that did not hold.
    pub fn failures(&self) -> impl Iterator<Item = &AssertionReport> {
        self.assertions.iter().filter(|a| !a.passed)
    }

    /// The unit `cycles` is counted in, for reports.
    fn cycle_unit(&self) -> &'static str {
        match self.step_mode {
            StepMode::Real => "cycles",
            StepMode::Assembly => "assembly steps",
        }
    }
}

impl fmt::Display for CaseReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let verdict = if self.passed() {
            "  ok".green()
        } else {
            "FAIL".red().bold()
        };
        // A case that never ran has no cycle count to put in the second column,
        // so do not pad out to one.
        match self.error.is_none() {
            true => write!(f, "  {verdict}  {:<40}", self.name)?,
            false => write!(f, "  {verdict}  {}", self.name)?,
        }
        if self.error.is_none() {
            write!(f, "{} {}", self.cycles, self.cycle_unit())?;
            if let Some(reason) = &self.stop_reason {
                write!(f, ", {reason}")?;
            }
        }
        writeln!(f)?;

        if let Some(error) = &self.error {
            // A parser error is a multi-line diagnostic with its own layout;
            // indenting every line of it keeps the report's shape.
            write!(f, "        {} ", "error:".red())?;
            writeln!(f, "{}", indent_continuations(&error.to_string()))?;
        }
        for assertion in self.failures() {
            assertion.write_to(f)?;
        }
        for warning in &self.assembler_warnings {
            writeln!(f, "        {} {warning}", "warning:".yellow())?;
        }
        for warning in &self.supervision_warnings {
            writeln!(f, "        {} {warning}", "warning:".yellow())?;
        }
        for note in &self.notes {
            writeln!(f, "        {} {note}", "note:".yellow())?;
        }
        Ok(())
    }
}

/// Indent every line of `text` after the first to the report's detail column.
fn indent_continuations(text: &str) -> String {
    text.replace('\n', "\n              ")
}

/// How many cases did what.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Counts {
    /// Cases where every expectation held.
    pub passed: usize,
    /// Cases that ran but where an expectation did not hold.
    pub failed: usize,
    /// Cases that could not run at all. Also counted in `failed`.
    pub errored: usize,
    /// Every case.
    pub total: usize,
}

/// The verdict on a whole test bench.
///
/// ```
/// # use emulator_2a_lib::testbench::{TestBench, TestCase};
/// let report = TestBench::new("demo")
///     .program("#! mrasm\n    STOP\n")
///     .case("halts", |case| case.expect_stopped())
///     .run();
///
/// assert!(report.passed());
/// assert_eq!(report.counts().passed, 1);
/// assert_eq!(report.exit_code(), 0);
/// ```
#[derive(Debug)]
#[non_exhaustive]
pub struct Report {
    /// The bench's name.
    pub name: String,
    /// One entry per case, in the order the cases were added.
    pub cases: Vec<CaseReport>,
    /// How long the whole bench took.
    pub duration: Duration,
}

impl Report {
    /// Did every case pass?
    pub fn passed(&self) -> bool {
        self.cases.iter().all(CaseReport::passed)
    }

    /// How many cases did what.
    pub fn counts(&self) -> Counts {
        let mut counts = Counts {
            total: self.cases.len(),
            ..Counts::default()
        };
        for case in &self.cases {
            if case.error.is_some() {
                counts.errored += 1;
            }
            if case.passed() {
                counts.passed += 1;
            } else {
                counts.failed += 1;
            }
        }
        counts
    }

    /// Every case that did not pass.
    pub fn failed(&self) -> impl Iterator<Item = &CaseReport> {
        self.cases.iter().filter(|case| !case.passed())
    }

    /// `0` if every case passed, `1` otherwise.
    ///
    /// For a harness that is a `main`:
    ///
    /// ```no_run
    /// # use emulator_2a_lib::testbench::TestBench;
    /// # let report = TestBench::new("x").program("#! mrasm\n STOP\n").run();
    /// println!("{report}");
    /// std::process::exit(report.exit_code());
    /// ```
    pub fn exit_code(&self) -> i32 {
        if self.passed() {
            0
        } else {
            1
        }
    }

    /// The headline, without colour: `"shift16: 4 passed, 2 failed (6 cases, 12.4ms)"`.
    pub fn summary(&self) -> String {
        let counts = self.counts();
        let mut summary = format!(
            "{}: {} passed, {} failed",
            self.name, counts.passed, counts.failed
        );
        if counts.errored > 0 {
            summary.push_str(&format!(" ({} could not run)", counts.errored));
        }
        summary.push_str(&format!(" ({} cases, {:.1?})", counts.total, self.duration));
        summary
    }
}

/// `{}` lists the failures; `{:#}` lists every case.
impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let counts = self.counts();
        let headline = if self.passed() {
            format!("{} passed", counts.passed).green().bold()
        } else {
            format!("{} passed, {} failed", counts.passed, counts.failed)
                .red()
                .bold()
        };
        writeln!(
            f,
            "{}: {headline}  ({} cases, {:.1?})",
            self.name.bold(),
            counts.total,
            self.duration
        )?;

        // The verbose form lists every case; the default one only the failures,
        // which is what a passing bench should print: nothing.
        let shown: Vec<&CaseReport> = if f.alternate() {
            self.cases.iter().collect()
        } else {
            self.failed().collect()
        };
        if shown.is_empty() {
            return Ok(());
        }
        writeln!(f)?;
        // A sweep can fail tens of thousands of times; a wall of them helps
        // nobody find the first one.
        const LIMIT: usize = 25;
        for case in shown.iter().take(LIMIT) {
            write!(f, "{case}")?;
        }
        if shown.len() > LIMIT {
            writeln!(f, "  ... and {} more", shown.len() - LIMIT)?;
        }
        Ok(())
    }
}

/// Run one case and judge it.
pub(crate) fn run_case(case: &TestCase, defaults: Option<&Defaults>) -> CaseReport {
    let retention = defaults.map(|d| d.retention).unwrap_or_default();
    let resolved = match case.resolve(defaults) {
        Ok(resolved) => resolved,
        Err(error) => return errored(case, error),
    };
    let step_mode = resolved.step_mode;
    let outcome = match super::engine::execute(&resolved) {
        Ok(outcome) => outcome,
        Err(error) => return errored(case, error),
    };

    let assertions = case
        .assertions
        .iter()
        .map(|assertion| judge(assertion, &outcome))
        .collect::<Vec<_>>();

    // A wave driven onto a pin the program has made an output goes nowhere, and
    // does so silently. Say so, because it explains almost every "my square
    // wave did nothing" failure.
    let notes = resolved
        .drives
        .iter()
        .map(|drive| drive.pin)
        .filter(|pin| outcome.machine.bus().board().uio_dir()[pin.index()])
        .map(note_for_output_pin)
        .collect();

    let assembler_warnings = outcome.assembler_warnings.clone();
    let supervision_warnings = outcome.supervision_warnings().to_vec();
    let passed = assertions.iter().all(|a| a.passed);
    CaseReport {
        name: case.name.clone(),
        error: None,
        cycles: outcome.cycles,
        stop_reason: Some(outcome.stop_reason.clone()),
        duration: outcome.duration,
        assertions,
        outcome: match retention {
            Retention::All => Some(outcome),
            Retention::FailuresOnly if !passed => Some(outcome),
            _ => None,
        },
        notes,
        assembler_warnings,
        supervision_warnings,
        step_mode,
    }
}

fn note_for_output_pin(pin: UioPin) -> String {
    format!("the program configured {pin} as an output, so anything driven onto it was ignored")
}

/// A case that never ran.
fn errored(case: &TestCase, error: Arc<ProgramError>) -> CaseReport {
    CaseReport {
        name: case.name.clone(),
        error: Some(error),
        cycles: 0,
        stop_reason: None,
        duration: Duration::default(),
        assertions: Vec::new(),
        outcome: None,
        notes: Vec::new(),
        assembler_warnings: Vec::new(),
        supervision_warnings: Vec::new(),
        step_mode: StepMode::Real,
    }
}

/// Check one expectation against a finished run.
fn judge(assertion: &Assertion, outcome: &RunOutcome) -> AssertionReport {
    match assertion {
        Assertion::Check {
            probe,
            matcher,
            note,
        } => {
            let found = probe.read(&outcome.machine, outcome.cycles);
            let (passed, mut message) = match matcher.check(&found) {
                Ok(passed) => (passed, None),
                // A matcher that cannot compare this kind of value is a failed
                // assertion, not a panic — a grading run must survive it.
                Err(mismatch) => (false, Some(mismatch.to_string())),
            };
            if !passed && message.is_none() {
                message = first_difference(matcher, &found);
            }
            AssertionReport {
                label: probe.label().into_owned(),
                expectation: matcher.describe(),
                found: Some(found),
                passed,
                message: match (message, note) {
                    (Some(message), _) => Some(message),
                    (None, Some(note)) => Some(note.to_string()),
                    (None, None) => None,
                },
            }
        }
        Assertion::Custom { label, check } => {
            let result = check(outcome);
            AssertionReport {
                label: label.to_string(),
                expectation: "to hold".to_string(),
                found: None,
                passed: result.is_ok(),
                message: result.err(),
            }
        }
    }
}

/// For a mismatched byte range, which byte first differed.
///
/// Scanning two 60-byte hex dumps by eye to find the one that moved is the kind
/// of work a report should have already done.
fn first_difference(matcher: &super::probe::Matcher, found: &Value) -> Option<String> {
    let super::probe::Matcher::Equals(Value::Bytes(expected)) = matcher else {
        return None;
    };
    let Value::Bytes(found) = found else {
        return None;
    };
    if expected.len() != found.len() {
        return Some(format!(
            "expected {} bytes, found {}",
            expected.len(),
            found.len()
        ));
    }
    expected
        .iter()
        .zip(found)
        .position(|(a, b)| a != b)
        .map(|index| format!("first differs at index {index}"))
}
