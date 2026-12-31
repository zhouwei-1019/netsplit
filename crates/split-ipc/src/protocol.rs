use serde::{Deserialize, Serialize};
use split_core::LocalConfig;

pub const DEFAULT_PIPE_NAME: &str = r"\\.\pipe\NetSplitService";
pub const DEFAULT_SOCKET_PATH: &str = "/var/run/netsplit.sock";

#[cfg(windows)]
pub const DEFAULT_ENDPOINT: &str = DEFAULT_PIPE_NAME;
#[cfg(unix)]
pub const DEFAULT_ENDPOINT: &str = DEFAULT_SOCKET_PATH;

pub const MAX_FRAME_BYTES: usize = 1024 * 1024; // 1 MiB cap

/// Strict allowlisted RPC commands accepted by the privileged background service.
/// Arbitrary shell execution or raw route parameters are intentionally forbidden.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "method", content = "params", rename_all = "camelCase")]
pub enum RpcRequest {
    Ping,
    GetSnapshot,
    GetConfig,
    SaveConfig {
        config: LocalConfig,
    },
    PreviewPlan {
        config: Option<LocalConfig>,
    },
    ApplySplit,
    DisableSplit,
    CleanupLegacyState,
    RunDiagnostics {
        internal_targets: Vec<String>,
        external_targets: Vec<String>,
    },
    ExportDiagnostics,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum RpcResponse {
    Ok { data: serde_json::Value },
    Err { code: String, message: String },
}

impl RpcResponse {
    pub fn ok<T: Serialize>(value: T) -> Self {
        match serde_json::to_value(value) {
            Ok(data) => RpcResponse::Ok { data },
            Err(err) => RpcResponse::Err {
                code: "SERIALIZE_ERROR".to_string(),
                message: err.to_string(),
            },
        }
    }

    pub fn err(code: impl Into<String>, message: impl Into<String>) -> Self {
        RpcResponse::Err {
            code: code.into(),
            message: message.into(),
        }
    }

    pub fn into_result<T: serde::de::DeserializeOwned>(self) -> Result<T, split_core::SplitError> {
        match self {
            RpcResponse::Ok { data } => serde_json::from_value(data)
                .map_err(|e| split_core::SplitError::State(format!("响应解析失败：{e}"))),
            RpcResponse::Err { code, message } => Err(match code.as_str() {
                "VALIDATION_ERROR" => split_core::SplitError::Validation(message),
                "CONFIG_ERROR" => split_core::SplitError::Config(message),
                "PLAN_ERROR" => split_core::SplitError::Plan(message),
                "CONFLICT_ERROR" => split_core::SplitError::Conflict(message),
                "EXTERNAL_MODIFIED" => split_core::SplitError::ExternalModified(message),
                "BUSY" => split_core::SplitError::Busy(message),
                "SERVICE_UNAVAILABLE" => split_core::SplitError::ServiceUnavailable(message),
                _ => split_core::SplitError::Os(message),
            }),
        }
    }
}
