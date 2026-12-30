//! Failures of Spul itself. A tool error is neither a pass nor a fail.

use crate::{
    codes::ErrorCode,
    protocol::{Error, ErrorKind},
};

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum ToolError {
    /// A stub that is not filled in yet.
    #[error("{0} is not implemented yet")]
    NotImplemented(&'static str),
    #[error("{0}")]
    Internal(String),
    /// A problem that `docs/errors` explains.
    #[error("{message}")]
    Known { code: ErrorCode, message: String },
}

impl ToolError {
    pub fn known(code: ErrorCode, message: impl Into<String>) -> Self {
        ToolError::Known {
            code,
            message: message.into(),
        }
    }

    /// The code of the problem, when it has one.
    pub fn code(&self) -> Option<ErrorCode> {
        match self {
            ToolError::Known { code, .. } => Some(*code),
            ToolError::NotImplemented(_) | ToolError::Internal(_) => None,
        }
    }
}

pub type ToolResult<T> = Result<T, ToolError>;

impl From<ToolError> for Error {
    fn from(e: ToolError) -> Self {
        let kind = match e {
            ToolError::NotImplemented(_) => ErrorKind::NotImplemented,
            ToolError::Internal(_) | ToolError::Known { .. } => ErrorKind::ToolError,
        };
        let error = Error::new(kind, e.to_string());
        match e.code() {
            Some(code) => error.with_code(code),
            None => error,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn not_implemented_maps_to_its_own_error_kind() {
        let e: Error = ToolError::NotImplemented("tree.get").into();
        assert_eq!(e.data.kind, ErrorKind::NotImplemented);
        assert_eq!(e.message, "tree.get is not implemented yet");
    }

    #[test]
    fn a_known_problem_keeps_its_code() {
        let e: Error = ToolError::known(ErrorCode::NoBrowser, "no browser").into();
        assert_eq!(e.data.kind, ErrorKind::ToolError);
        assert_eq!(e.data.error_code.as_deref(), Some("no-browser"));
    }

    #[test]
    fn internal_failures_are_tool_errors() {
        let e: Error = ToolError::Internal("browser crashed".into()).into();
        assert_eq!(e.data.kind, ErrorKind::ToolError);
        assert_eq!(e.code, -32000);
    }
}
