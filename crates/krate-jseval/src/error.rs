use std::fmt;
use std::path::PathBuf;

/// One module failure: an unresolved import, an unreadable file or a syntax
/// error. `file` is absolute and `line`/`col` are 1-based; all three are unset
/// when the failure has no source location.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleMessage {
    pub file: Option<PathBuf>,
    pub line: u32,
    pub col: u32,
    pub text: String,
    /// The source line the location points into, without its line ending.
    pub line_text: String,
}

/// A JavaScript error raised by the evaluated script itself and reported
/// through `globalThis.__krateEvalError`, as opposed to a module or engine
/// failure. Mirrors Go's `jseval.ThrownError`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThrownError {
    pub text: String,
}

impl fmt::Display for ThrownError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

impl std::error::Error for ThrownError {}

/// Why an evaluation failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EvalError {
    /// The entry or a module it imports could not be resolved, read or
    /// parsed. The counterpart of Go's `jseval.BundleError`; its text starts
    /// with the same "bundling entry:" line.
    Module(Vec<ModuleMessage>),
    /// The script reported its own failure through `__krateEvalError`.
    Thrown(ThrownError),
    /// An uncaught exception or rejection while the modules ran.
    Runtime { message: String },
    /// The engine ran out of memory (see `KRATE_JS_MEMORY_MB`).
    OutOfMemory { message: String },
    /// The evaluation ran past its time limit (see `KRATE_JS_TIMEOUT`).
    Timeout { message: String },
    /// The entry finished without assigning `__krateEvalResult`.
    NoResult,
    /// The engine could not be set up, or a value could not be converted.
    Engine { message: String },
}

impl EvalError {
    /// The module messages of a `Module` error, empty otherwise.
    pub fn module_messages(&self) -> &[ModuleMessage] {
        match self {
            EvalError::Module(m) => m,
            _ => &[],
        }
    }

    /// The thrown error, when the script reported one.
    pub fn as_thrown(&self) -> Option<&ThrownError> {
        match self {
            EvalError::Thrown(t) => Some(t),
            _ => None,
        }
    }
}

impl fmt::Display for EvalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EvalError::Module(msgs) => {
                f.write_str("bundling entry:\n")?;
                for m in msgs {
                    match &m.file {
                        Some(file) if m.line > 0 => writeln!(
                            f,
                            "{}:{}:{}: {}",
                            file.display(),
                            m.line,
                            m.col.saturating_sub(1),
                            m.text
                        )?,
                        Some(file) => writeln!(f, "{}: {}", file.display(), m.text)?,
                        None => writeln!(f, "{}", m.text)?,
                    }
                }
                Ok(())
            }
            EvalError::Thrown(t) => f.write_str(&t.text),
            EvalError::Runtime { message }
            | EvalError::OutOfMemory { message }
            | EvalError::Timeout { message }
            | EvalError::Engine { message } => f.write_str(message),
            EvalError::NoResult => write!(
                f,
                "entry produced no {} (the module may have run out of memory; KRATE_JS_MEMORY_MB raises the limit)",
                crate::RESULT_GLOBAL
            ),
        }
    }
}

impl std::error::Error for EvalError {}
