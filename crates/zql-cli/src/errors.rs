use serde_json::Value;
use std::fmt;
use zql_core::ZqlError;

/// Standardized CLI process exit codes matching ZQL CLI contract.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum ExitCode {
    Ok = 0,
    ExecutionFailed = 1,
    UsageError = 2,
    AuthError = 3,
    DiffDetected = 4,
    Unreachable = 5,
    IncompatibleVersion = 6,
    Interrupted = 130,
}

impl ExitCode {
    pub const fn as_i32(self) -> i32 {
        self as i32
    }
}

/// Structured CLI error carrying exit code, machine-readable `[CODE]`, and optional JSON details.
#[derive(Clone, Debug)]
pub struct CliError {
    pub exit_code: ExitCode,
    pub code: String,
    pub message: String,
    pub details: Option<Value>,
}

impl CliError {
    pub fn new(exit_code: ExitCode, code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            exit_code,
            code: code.into(),
            message: message.into(),
            details: None,
        }
    }

    pub fn usage(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new(ExitCode::UsageError, code, message)
    }

    pub fn auth(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new(ExitCode::AuthError, code, message)
    }

    pub fn unreachable(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new(ExitCode::Unreachable, code, message)
    }

    pub fn execution(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new(ExitCode::ExecutionFailed, code, message)
    }

    pub fn incompatible(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new(ExitCode::IncompatibleVersion, code, message)
    }

    pub fn interrupted(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new(ExitCode::Interrupted, code, message)
    }

    pub fn diff_detected(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new(ExitCode::DiffDetected, code, message)
    }

    pub fn with_details(mut self, details: Value) -> Self {
        self.details = Some(details);
        self
    }
}

impl fmt::Display for CliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{}] {}", self.code, self.message)
    }
}

impl std::error::Error for CliError {}

impl From<ZqlError> for CliError {
    fn from(err: ZqlError) -> Self {
        let exit_code = match err.status {
            401 | 403 => ExitCode::AuthError,
            400 => ExitCode::UsageError,
            _ => ExitCode::ExecutionFailed,
        };
        let mut cli_err = CliError::new(exit_code, err.code.as_str(), err.message);
        if let Some(details) = err.details {
            cli_err.details = Some(details);
        }
        cli_err
    }
}

pub type CliResult<T> = Result<T, CliError>;
