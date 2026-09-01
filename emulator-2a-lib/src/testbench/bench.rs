//! A collection of cases sharing a program and its defaults.

use std::time::Instant;

use crate::machine::{MachineConfig, StepMode};

use super::{case::TestCase, program::Program, report::Report};

/// How much of each run a [`Report`] keeps.
///
/// A 65 536-case sweep that retained every finished machine would hold on to
/// tens of megabytes for no reason, so the default keeps only what failed.
/// Cycle counts, stop reasons and timings are always reported either way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Retention {
    /// Keep the finished machine only for cases that failed. The default.
    #[default]
    FailuresOnly,
    /// Keep every finished machine.
    All,
    /// Keep none of them.
    None,
}

/// The values a case inherits from its bench.
#[derive(Debug, Default, Clone)]
pub(crate) struct Defaults {
    pub program: Option<Program>,
    pub machine_config: Option<MachineConfig>,
    pub max_cycles: Option<usize>,
    pub step_mode: Option<StepMode>,
    pub retention: Retention,
}

/// A named collection of [`TestCase`]s that share a program and its defaults.
///
/// ```
/// # use emulator_2a_lib::testbench::{TestBench, TestCase};
/// const DOUBLE: &str = r#"#! mrasm
///     LD R0, (0xFE)
///     LSL R0
///     ST (0xFF), R0
///     STOP
/// "#;
///
/// let mut bench = TestBench::new("double").program(DOUBLE).max_cycles(1_000);
/// for input in [0u8, 1, 3, 100] {
///     bench.add(
///         TestCase::new(format!("double {input}"))
///             .input_fe(input)
///             .expect_stopped()
///             .expect_output_ff(input.wrapping_mul(2)),
///     );
/// }
///
/// let report = bench.run();
/// assert!(report.passed(), "{}", report);
/// assert_eq!(report.counts().total, 4);
/// ```
#[derive(Debug, Clone)]
pub struct TestBench {
    name: String,
    defaults: Defaults,
    cases: Vec<TestCase>,
}

impl TestBench {
    /// A new, empty bench with the given name.
    pub fn new(name: impl Into<String>) -> Self {
        TestBench {
            name: name.into(),
            defaults: Defaults::default(),
            cases: Vec::new(),
        }
    }

    /// This bench's name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The cases in this bench.
    pub fn cases(&self) -> &[TestCase] {
        &self.cases
    }

    /// The program every case runs unless it names its own.
    pub fn program(mut self, program: impl Into<Program>) -> Self {
        self.defaults.program = Some(program.into());
        self
    }

    /// The starting configuration every case uses unless it sets its own input.
    pub fn machine_config(mut self, config: MachineConfig) -> Self {
        self.defaults.machine_config = Some(config);
        self
    }

    /// The cycle budget every case uses unless it sets its own.
    pub fn max_cycles(mut self, cycles: usize) -> Self {
        self.defaults.max_cycles = Some(cycles);
        self
    }

    /// The step mode every case uses unless it sets its own.
    pub fn step_mode(mut self, mode: StepMode) -> Self {
        self.defaults.step_mode = Some(mode);
        self
    }

    /// How much of each run to keep in the report.
    pub fn retention(mut self, retention: Retention) -> Self {
        self.defaults.retention = retention;
        self
    }

    /// Add a case.
    pub fn add(&mut self, case: TestCase) -> &mut Self {
        self.cases.push(case);
        self
    }

    /// Add a case built inline, keeping the chain going.
    pub fn case(
        mut self,
        name: impl Into<String>,
        build: impl FnOnce(TestCase) -> TestCase,
    ) -> Self {
        self.cases.push(build(TestCase::new(name)));
        self
    }

    /// Add many cases at once, i.e. a generated sweep.
    pub fn extend(&mut self, cases: impl IntoIterator<Item = TestCase>) -> &mut Self {
        self.cases.extend(cases);
        self
    }

    /// Run every case in order and judge them all.
    ///
    /// Never panics: a case whose program will not compile is a failing case.
    pub fn run(&self) -> Report {
        let started = Instant::now();
        let cases = self
            .cases
            .iter()
            .map(|case| super::report::run_case(case, Some(&self.defaults)))
            .collect();
        Report {
            name: self.name.clone(),
            cases,
            duration: started.elapsed(),
        }
    }

    /// Run every case across all available cores.
    ///
    /// Cases are independent — each builds its own machine — so this is a plain
    /// speed-up with no change in results. The report keeps the declared order.
    #[cfg(not(target_family = "wasm"))]
    pub fn run_parallel(&self) -> Report {
        let threads = std::thread::available_parallelism()
            .map(|count| count.get())
            .unwrap_or(1)
            .min(self.cases.len().max(1));
        if threads <= 1 {
            return self.run();
        }

        let started = Instant::now();
        let defaults = &self.defaults;
        // Each thread takes every `threads`-th case, so the work spreads evenly
        // even when the cases differ wildly in cost.
        let mut cases: Vec<_> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..threads)
                .map(|offset| {
                    let cases = &self.cases;
                    scope.spawn(move || {
                        cases
                            .iter()
                            .enumerate()
                            .skip(offset)
                            .step_by(threads)
                            .map(|(index, case)| {
                                (index, super::report::run_case(case, Some(defaults)))
                            })
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            handles
                .into_iter()
                .flat_map(|handle| handle.join().expect("a test case panicked"))
                .collect()
        });
        cases.sort_by_key(|(index, _)| *index);

        Report {
            name: self.name.clone(),
            cases: cases.into_iter().map(|(_, report)| report).collect(),
            duration: started.elapsed(),
        }
    }
}
