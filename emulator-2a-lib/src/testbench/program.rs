//! The program under test: where its source comes from, and how it is compiled.

use std::{
    any::Any,
    fmt,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

use thiserror::Error;

use crate::{
    compiler::{ByteCode, Translator},
    parser::{AsmParser, ParserError},
};

/// Everything that can go wrong between "here is a program" and "here is byte code".
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum ProgramError {
    /// The source file could not be read.
    #[error("could not read {}: {source}", path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// The source did not parse.
    #[error("{0}")]
    Parse(#[from] ParserError),
    /// The compiler aborted.
    ///
    /// [`Translator::compile`] returns [`ByteCode`], not a [`Result`], and
    /// panics on a handful of inputs — a backward `.ORG`, a label whose
    /// reference differs in case from its definition, `DEC` with a non-register
    /// operand. A testbench compiles programs it did not write, so it catches
    /// that panic and turns it into a failing case instead of an aborted run.
    #[error("the compiler aborted: {message}")]
    CompilerPanic { message: String },
}

/// Where a [`Program`]'s bytes come from.
#[derive(Debug, Clone)]
enum Source {
    /// Assembly source text, held in memory.
    Text(String),
    /// A path to read assembly source from, when the program is first compiled.
    File(PathBuf),
    /// Byte code that has already been compiled. Never fails.
    Compiled(ByteCode),
}

#[derive(Debug)]
struct ProgramInner {
    source: Source,
    /// Filled on the first call to [`Program::compiled`] and never again.
    compiled: OnceLock<Result<ByteCode, Arc<ProgramError>>>,
}

/// A program under test.
///
/// Cheap to clone, and compiled **at most once** however many cases share it —
/// which is what makes a 65 536-case input sweep affordable.
///
/// ```
/// # use emulator_2a_lib::testbench::Program;
/// let program = Program::source(r#"#! mrasm
///     STOP
/// "#);
/// assert!(program.compiled().is_ok());
///
/// // A program that does not parse fails here, not at run time.
/// let broken = Program::source("this is not assembly");
/// assert!(broken.compiled().is_err());
/// ```
#[derive(Debug, Clone)]
pub struct Program {
    inner: Arc<ProgramInner>,
}

impl Program {
    /// A program given as assembly source text.
    ///
    /// The text must start with the `#! mrasm` shebang, like every other
    /// program this emulator accepts.
    pub fn source(text: impl Into<String>) -> Self {
        Program::with_source(Source::Text(text.into()))
    }

    /// A program to be read from `path`.
    ///
    /// The file is read when the program is first compiled, not now, so a
    /// missing file surfaces as a failing case rather than as a panic while a
    /// test bench is still being built.
    pub fn file(path: impl Into<PathBuf>) -> Self {
        Program::with_source(Source::File(path.into()))
    }

    /// A program that has already been compiled.
    ///
    /// Compilation cannot fail from here, so [`compiled`](Program::compiled) is
    /// infallible for such a program.
    pub fn bytecode(code: ByteCode) -> Self {
        Program::with_source(Source::Compiled(code))
    }

    fn with_source(source: Source) -> Self {
        Program {
            inner: Arc::new(ProgramInner {
                source,
                compiled: OnceLock::new(),
            }),
        }
    }

    /// The compiled byte code, compiling it if this is the first call.
    ///
    /// The result — success or failure — is cached, so every later call is free
    /// and every case in a bench sees the same outcome.
    pub fn compiled(&self) -> Result<&ByteCode, Arc<ProgramError>> {
        self.inner
            .compiled
            .get_or_init(|| compile(&self.inner.source).map_err(Arc::new))
            .as_ref()
            .map_err(Arc::clone)
    }

    /// A short name for this program, for use in reports.
    ///
    /// The file name for a program read from disk, and `<inline>` otherwise.
    pub fn label(&self) -> &str {
        match &self.inner.source {
            Source::File(path) => path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("<file>"),
            Source::Text(_) => "<inline>",
            Source::Compiled(_) => "<bytecode>",
        }
    }

    /// The path this program is read from, if any.
    pub fn path(&self) -> Option<&Path> {
        match &self.inner.source {
            Source::File(path) => Some(path),
            _ => None,
        }
    }
}

impl fmt::Display for Program {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

impl From<&str> for Program {
    fn from(text: &str) -> Self {
        Program::source(text)
    }
}

impl From<String> for Program {
    fn from(text: String) -> Self {
        Program::source(text)
    }
}

impl From<&Path> for Program {
    fn from(path: &Path) -> Self {
        Program::file(path)
    }
}

impl From<PathBuf> for Program {
    fn from(path: PathBuf) -> Self {
        Program::file(path)
    }
}

impl From<ByteCode> for Program {
    fn from(code: ByteCode) -> Self {
        Program::bytecode(code)
    }
}

fn compile(source: &Source) -> Result<ByteCode, ProgramError> {
    let text = match source {
        Source::Compiled(code) => return Ok(code.clone()),
        Source::Text(text) => text.clone(),
        Source::File(path) => std::fs::read_to_string(path).map_err(|source| ProgramError::Io {
            path: path.clone(),
            source,
        })?,
    };
    let asm = AsmParser::parse(&text)?;
    // `Translator::compile` aborts on a few inputs rather than returning an
    // error. Catching that here is what keeps one bad submission from taking
    // down a whole grading run. Note the panic message is still printed by the
    // default panic hook, and that this is inert under `panic = "abort"`.
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| Translator::compile(&asm))).map_err(
        |payload| ProgramError::CompilerPanic {
            message: panic_message(&payload),
        },
    )
}

/// The message a panic carried, as far as it can be recovered.
fn panic_message(payload: &Box<dyn Any + Send>) -> String {
    if let Some(message) = payload.downcast_ref::<&str>() {
        (*message).to_string()
    } else if let Some(message) = payload.downcast_ref::<String>() {
        message.clone()
    } else {
        "no message".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VALID: &str = r#"#! mrasm
        INC R0
        STOP
    "#;

    #[test]
    fn source_programs_compile() {
        let program = Program::source(VALID);
        assert_eq!(
            program.compiled().expect("should compile").bytes().count(),
            2
        );
        assert_eq!(program.label(), "<inline>");
    }

    #[test]
    fn a_program_compiles_only_once() {
        let program = Program::source(VALID);
        let first = program.compiled().expect("should compile") as *const ByteCode;
        let second = program.compiled().expect("should compile") as *const ByteCode;
        assert_eq!(first, second, "the byte code should be cached, not rebuilt");
    }

    #[test]
    fn a_parse_error_is_reported_not_panicked() {
        let program = Program::source("this is not assembly");
        let error = program.compiled().expect_err("should not parse");
        assert!(matches!(*error, ProgramError::Parse(_)));
        // And the failure is cached just like a success.
        assert!(program.compiled().is_err());
    }

    #[test]
    fn a_missing_file_is_reported_not_panicked() {
        let program = Program::file("/nonexistent/program.asm");
        let error = program.compiled().expect_err("should not be readable");
        assert!(matches!(*error, ProgramError::Io { .. }));
    }

    #[test]
    fn files_compile_and_are_labelled_by_their_name() {
        let program = Program::file("../testing/programs/23-just-halt.asm");
        assert!(program.compiled().is_ok());
        assert_eq!(program.label(), "23-just-halt.asm");
    }

    #[test]
    fn a_compiler_abort_is_caught() {
        // A backward `.ORG` makes the translator abort rather than return.
        let program = Program::source(
            r#"#! mrasm
                .ORG 10
                CLR R0
                .ORG 0
                CLR R1
            "#,
        );
        let error = program.compiled().expect_err("the compiler should abort");
        assert!(
            matches!(*error, ProgramError::CompilerPanic { .. }),
            "expected a caught compiler abort, got {}",
            error
        );
    }

    #[test]
    fn already_compiled_programs_never_fail() {
        let code = Program::source(VALID)
            .compiled()
            .expect("should compile")
            .clone();
        let program = Program::bytecode(code);
        assert!(program.compiled().is_ok());
    }

    #[test]
    fn programs_are_cheap_to_clone_and_share_their_compilation() {
        let program = Program::source(VALID);
        let clone = program.clone();
        let first = program.compiled().expect("should compile") as *const ByteCode;
        let second = clone.compiled().expect("should compile") as *const ByteCode;
        assert_eq!(first, second, "clones should share the compiled byte code");
    }
}
