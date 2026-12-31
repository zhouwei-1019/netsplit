use thiserror::Error;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum SplitError {
    #[error("{0}")]
    Validation(String),

    #[error("{0}")]
    Config(String),

    #[error("{0}")]
    Plan(String),

    #[error("{0}")]
    Conflict(String),

    #[error("{0}")]
    State(String),

    #[error("{0}")]
    ExternalModified(String),

    #[error("{0}")]
    Os(String),

    #[error("{0}")]
    Io(String),

    #[error("{0}")]
    Busy(String),

    #[error("{0}")]
    ServiceUnavailable(String),
}

impl SplitError {
    pub fn code(&self) -> &'static str {
        match self {
            SplitError::Validation(_) => "VALIDATION_ERROR",
            SplitError::Config(_) => "CONFIG_ERROR",
            SplitError::Plan(_) => "PLAN_ERROR",
            SplitError::Conflict(_) => "CONFLICT_ERROR",
            SplitError::State(_) => "STATE_ERROR",
            SplitError::ExternalModified(_) => "EXTERNAL_MODIFIED",
            SplitError::Os(_) => "OS_ERROR",
            SplitError::Io(_) => "IO_ERROR",
            SplitError::Busy(_) => "BUSY",
            SplitError::ServiceUnavailable(_) => "SERVICE_UNAVAILABLE",
        }
    }
}

impl From<std::io::Error> for SplitError {
    fn from(err: std::io::Error) -> Self {
        SplitError::Io(err.to_string())
    }
}

impl From<serde_json::Error> for SplitError {
    fn from(err: serde_json::Error) -> Self {
        SplitError::State(format!("JSON 解析失败：{err}"))
    }
}
