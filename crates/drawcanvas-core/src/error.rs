//! Error envelope shared by application use-cases.
//!
//! Contract source: `docs/migration/core-contracts.md` §6.
//!
//! The stable contract is `code` plus the optional `detail`; `message` is only
//! for display. Callers must never put credentials, request bodies, or remote
//! error payloads into `message`.

use serde::ser::{Serialize, SerializeStruct, Serializer};
use std::fmt;

/// The 25 frozen desktop error codes (core-contracts §6.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ErrorCode {
    Cancelled,
    InvalidInput,
    InvalidFile,
    NotFound,
    IoError,
    StorageConflict,
    Unauthorized,
    EncryptionUnavailable,
    ProviderError,
    ProviderNetwork,
    ProviderDns,
    ProviderConnectionRefused,
    ProviderConnectionClosed,
    ProviderTls,
    ProviderTimeout,
    ProviderAuthentication,
    ProviderRateLimit,
    ProviderRemote,
    ProviderInvalidResponse,
    UpdateNetwork,
    UpdateTimeout,
    UpdateRateLimit,
    UpdateRemote,
    UpdateInvalidResponse,
    UnsupportedProvider,
}

impl ErrorCode {
    pub const ALL: [ErrorCode; 25] = [
        ErrorCode::Cancelled,
        ErrorCode::InvalidInput,
        ErrorCode::InvalidFile,
        ErrorCode::NotFound,
        ErrorCode::IoError,
        ErrorCode::StorageConflict,
        ErrorCode::Unauthorized,
        ErrorCode::EncryptionUnavailable,
        ErrorCode::ProviderError,
        ErrorCode::ProviderNetwork,
        ErrorCode::ProviderDns,
        ErrorCode::ProviderConnectionRefused,
        ErrorCode::ProviderConnectionClosed,
        ErrorCode::ProviderTls,
        ErrorCode::ProviderTimeout,
        ErrorCode::ProviderAuthentication,
        ErrorCode::ProviderRateLimit,
        ErrorCode::ProviderRemote,
        ErrorCode::ProviderInvalidResponse,
        ErrorCode::UpdateNetwork,
        ErrorCode::UpdateTimeout,
        ErrorCode::UpdateRateLimit,
        ErrorCode::UpdateRemote,
        ErrorCode::UpdateInvalidResponse,
        ErrorCode::UnsupportedProvider,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            ErrorCode::Cancelled => "CANCELLED",
            ErrorCode::InvalidInput => "INVALID_INPUT",
            ErrorCode::InvalidFile => "INVALID_FILE",
            ErrorCode::NotFound => "NOT_FOUND",
            ErrorCode::IoError => "IO_ERROR",
            ErrorCode::StorageConflict => "STORAGE_CONFLICT",
            ErrorCode::Unauthorized => "UNAUTHORIZED",
            ErrorCode::EncryptionUnavailable => "ENCRYPTION_UNAVAILABLE",
            ErrorCode::ProviderError => "PROVIDER_ERROR",
            ErrorCode::ProviderNetwork => "PROVIDER_NETWORK",
            ErrorCode::ProviderDns => "PROVIDER_DNS",
            ErrorCode::ProviderConnectionRefused => "PROVIDER_CONNECTION_REFUSED",
            ErrorCode::ProviderConnectionClosed => "PROVIDER_CONNECTION_CLOSED",
            ErrorCode::ProviderTls => "PROVIDER_TLS",
            ErrorCode::ProviderTimeout => "PROVIDER_TIMEOUT",
            ErrorCode::ProviderAuthentication => "PROVIDER_AUTHENTICATION",
            ErrorCode::ProviderRateLimit => "PROVIDER_RATE_LIMIT",
            ErrorCode::ProviderRemote => "PROVIDER_REMOTE",
            ErrorCode::ProviderInvalidResponse => "PROVIDER_INVALID_RESPONSE",
            ErrorCode::UpdateNetwork => "UPDATE_NETWORK",
            ErrorCode::UpdateTimeout => "UPDATE_TIMEOUT",
            ErrorCode::UpdateRateLimit => "UPDATE_RATE_LIMIT",
            ErrorCode::UpdateRemote => "UPDATE_REMOTE",
            ErrorCode::UpdateInvalidResponse => "UPDATE_INVALID_RESPONSE",
            ErrorCode::UnsupportedProvider => "UNSUPPORTED_PROVIDER",
        }
    }
}

/// Optional `detail` values approved by plan §5.1 D11. Unknown/missing detail
/// must degrade to the `code`; UI must never require it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ErrorDetail {
    ModelNotConfigured,
    ProviderNotConfigured,
    KeyDecryptFailed,
    UnsupportedImageSize,
    ResponseTooLarge,
    StorageWriteFailed,
}

impl ErrorDetail {
    pub const ALL: [ErrorDetail; 6] = [
        ErrorDetail::ModelNotConfigured,
        ErrorDetail::ProviderNotConfigured,
        ErrorDetail::KeyDecryptFailed,
        ErrorDetail::UnsupportedImageSize,
        ErrorDetail::ResponseTooLarge,
        ErrorDetail::StorageWriteFailed,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            ErrorDetail::ModelNotConfigured => "MODEL_NOT_CONFIGURED",
            ErrorDetail::ProviderNotConfigured => "PROVIDER_NOT_CONFIGURED",
            ErrorDetail::KeyDecryptFailed => "KEY_DECRYPT_FAILED",
            ErrorDetail::UnsupportedImageSize => "UNSUPPORTED_IMAGE_SIZE",
            ErrorDetail::ResponseTooLarge => "RESPONSE_TOO_LARGE",
            ErrorDetail::StorageWriteFailed => "STORAGE_WRITE_FAILED",
        }
    }
}

/// Optional, machine-readable coordination payload for the four frozen
/// stage-3 conflict shapes. It never contains prompts, secrets or paths.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ErrorContext {
    Revision {
        expected: u64,
        current: u64,
    },
    ConfigRevision {
        expected: u64,
        current: u64,
    },
    TaskInputChanged {
        task_id: String,
        attempt: u64,
        state: String,
        active_input_revision: String,
        requested_input_revision: String,
    },
    MediaLimit {
        modality: String,
        model_key: String,
        limit: u64,
        actual: u64,
    },
}

impl Serialize for ErrorContext {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Revision { expected, current } => {
                let mut state = serializer.serialize_struct("RevisionContext", 3)?;
                state.serialize_field("kind", "revision")?;
                state.serialize_field("expected", expected)?;
                state.serialize_field("current", current)?;
                state.end()
            }
            Self::ConfigRevision { expected, current } => {
                let mut state = serializer.serialize_struct("ConfigRevisionContext", 3)?;
                state.serialize_field("kind", "config_revision")?;
                state.serialize_field("expected", expected)?;
                state.serialize_field("current", current)?;
                state.end()
            }
            Self::TaskInputChanged {
                task_id,
                attempt,
                state,
                active_input_revision,
                requested_input_revision,
            } => {
                let mut value = serializer.serialize_struct("TaskInputContext", 6)?;
                value.serialize_field("kind", "task_input_changed")?;
                value.serialize_field("taskId", task_id)?;
                value.serialize_field("attempt", attempt)?;
                value.serialize_field("state", state)?;
                value.serialize_field("activeInputRevision", active_input_revision)?;
                value.serialize_field("requestedInputRevision", requested_input_revision)?;
                value.end()
            }
            Self::MediaLimit {
                modality,
                model_key,
                limit,
                actual,
            } => {
                let mut value = serializer.serialize_struct("MediaLimitContext", 5)?;
                value.serialize_field("kind", "media_limit")?;
                value.serialize_field("modality", modality)?;
                value.serialize_field("modelKey", model_key)?;
                value.serialize_field("limit", limit)?;
                value.serialize_field("actual", actual)?;
                value.end()
            }
        }
    }
}

/// User-facing error returned by application use-cases.
///
/// `message` is sanitized (no control characters, bounded length). It is not a
/// stable contract: branch on `code`/`detail`, never on the text.
#[derive(Clone, PartialEq, Eq)]
pub struct DesktopError {
    code: ErrorCode,
    detail: Option<ErrorDetail>,
    context: Option<Box<ErrorContext>>,
    message: String,
}

impl DesktopError {
    /// Maximum length of a user-visible message in characters.
    pub const MAX_MESSAGE_CHARS: usize = 500;

    pub fn new(code: ErrorCode, detail: Option<ErrorDetail>, message: impl AsRef<str>) -> Self {
        Self {
            code,
            detail,
            context: None,
            message: sanitize_message(message.as_ref()),
        }
    }

    /// Error with the canonical Chinese message for `code`.
    pub fn from_code(code: ErrorCode) -> Self {
        Self::new(code, None, default_message(code))
    }

    pub fn code(&self) -> ErrorCode {
        self.code
    }

    pub fn detail(&self) -> Option<ErrorDetail> {
        self.detail
    }

    pub fn context(&self) -> Option<&ErrorContext> {
        self.context.as_deref()
    }

    pub fn with_context(mut self, context: ErrorContext) -> Self {
        self.context = Some(Box::new(context));
        self
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    /// Safe single-line summary for structured logs. The message is included
    /// only because it is sanitized by construction; callers still must not
    /// pass secrets into [`DesktopError::new`].
    pub fn log_line(&self) -> String {
        let context = self
            .context
            .as_ref()
            .map(|_| " context=<redacted-kind>")
            .unwrap_or("");
        match self.detail {
            Some(detail) => format!(
                "code={} detail={}{} message={}",
                self.code.as_str(),
                detail.as_str(),
                context,
                self.message
            ),
            None => format!(
                "code={}{} message={}",
                self.code.as_str(),
                context,
                self.message
            ),
        }
    }
}

impl Serialize for DesktopError {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut state = serializer.serialize_struct("DesktopError", 4)?;
        state.serialize_field("code", self.code.as_str())?;
        if let Some(detail) = self.detail {
            state.serialize_field("detail", detail.as_str())?;
        }
        if let Some(context) = &self.context {
            state.serialize_field("context", context)?;
        }
        state.serialize_field("message", &self.message)?;
        state.end()
    }
}

impl fmt::Debug for DesktopError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DesktopError")
            .field("code", &self.code.as_str())
            .field("detail", &self.detail.map(ErrorDetail::as_str))
            .field("context", &self.context)
            .field("message", &self.message)
            .finish()
    }
}

impl fmt::Display for DesktopError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for DesktopError {}

/// Result envelope used by use-cases. The UI boundary renders `Ok` as
/// `{ok:true,value}` and `Err` as `{ok:false,error}` (core-contracts §6.1).
pub type DesktopResult<T> = Result<T, DesktopError>;

/// Remove control characters (including CR/LF/TAB), trim, and bound length.
///
/// This does not try to detect secrets: callers must never pass credential or
/// request-body values into an error message in the first place. Remote
/// provider text must be mapped to a local message before it reaches here.
pub fn sanitize_message(input: &str) -> String {
    let mut cleaned = String::with_capacity(input.len());
    let mut last_was_space = false;
    for ch in input.chars() {
        let ch = if ch.is_control() { ' ' } else { ch };
        if ch == ' ' {
            if last_was_space {
                continue;
            }
            last_was_space = true;
        } else {
            last_was_space = false;
        }
        cleaned.push(ch);
    }
    cleaned
        .trim()
        .chars()
        .take(DesktopError::MAX_MESSAGE_CHARS)
        .collect()
}

fn default_message(code: ErrorCode) -> &'static str {
    match code {
        ErrorCode::Cancelled => "操作已取消",
        ErrorCode::InvalidInput => "输入参数无效",
        ErrorCode::InvalidFile => "文件格式无效或文件过大",
        ErrorCode::NotFound => "请求的内容不存在",
        ErrorCode::IoError => "本地文件读写失败",
        ErrorCode::StorageConflict => "目标状态已变化或不可用，请刷新后重试",
        ErrorCode::Unauthorized => "请求未通过授权校验",
        ErrorCode::EncryptionUnavailable => "系统安全存储不可用",
        ErrorCode::ProviderError => "服务商配置或请求出错",
        ErrorCode::ProviderNetwork => "无法连接到服务商",
        ErrorCode::ProviderDns => "服务商域名解析失败",
        ErrorCode::ProviderConnectionRefused => "服务商拒绝连接",
        ErrorCode::ProviderConnectionClosed => "服务商提前断开连接",
        ErrorCode::ProviderTls => "服务商 TLS 证书校验失败",
        ErrorCode::ProviderTimeout => "服务商请求超时",
        ErrorCode::ProviderAuthentication => "服务商鉴权失败",
        ErrorCode::ProviderRateLimit => "服务商限流或额度不足",
        ErrorCode::ProviderRemote => "服务商拒绝请求",
        ErrorCode::ProviderInvalidResponse => "服务商返回内容无效",
        ErrorCode::UpdateNetwork => "检查更新时网络失败",
        ErrorCode::UpdateTimeout => "检查更新超时",
        ErrorCode::UpdateRateLimit => "检查更新被限流",
        ErrorCode::UpdateRemote => "更新服务返回异常",
        ErrorCode::UpdateInvalidResponse => "更新数据格式无效",
        ErrorCode::UnsupportedProvider => "服务商适配器不支持该模态",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn all_25_codes_are_unique_and_stable() {
        assert_eq!(ErrorCode::ALL.len(), 25);
        let mut seen = HashSet::new();
        for code in ErrorCode::ALL {
            assert!(seen.insert(code.as_str()), "duplicate code: {code:?}");
            assert!(!default_message(code).is_empty());
        }
    }

    #[test]
    fn detail_enum_is_the_frozen_six() {
        assert_eq!(ErrorDetail::ALL.len(), 6);
        let strings: Vec<_> = ErrorDetail::ALL.iter().map(|d| d.as_str()).collect();
        assert_eq!(
            strings,
            vec![
                "MODEL_NOT_CONFIGURED",
                "PROVIDER_NOT_CONFIGURED",
                "KEY_DECRYPT_FAILED",
                "UNSUPPORTED_IMAGE_SIZE",
                "RESPONSE_TOO_LARGE",
                "STORAGE_WRITE_FAILED",
            ]
        );
    }

    #[test]
    fn message_is_sanitized_and_bounded() {
        let long = "x".repeat(DesktopError::MAX_MESSAGE_CHARS + 50);
        let error = DesktopError::new(ErrorCode::InvalidInput, None, format!("a\r\nb\tc {long}"));
        assert!(!error.message().contains('\n'));
        assert!(!error.message().contains('\t'));
        assert!(error.message().starts_with("a b c"));
        assert_eq!(
            error.message().chars().count(),
            DesktopError::MAX_MESSAGE_CHARS
        );
        assert!(error.log_line().starts_with("code=INVALID_INPUT"));
    }

    #[test]
    fn context_is_boxed_without_changing_the_wire_shape() {
        assert!(
            std::mem::size_of::<DesktopError>() <= 128,
            "DesktopError must not trip result_large_err"
        );
        let error = DesktopError::from_code(ErrorCode::StorageConflict).with_context(
            ErrorContext::Revision {
                expected: 1,
                current: 2,
            },
        );
        assert_eq!(
            error.context(),
            Some(&ErrorContext::Revision {
                expected: 1,
                current: 2
            })
        );
        let value = serde_json::to_value(&error).unwrap();
        assert_eq!(value["context"]["kind"], "revision");
        assert_eq!(value["context"]["expected"], 1);
        assert_eq!(value["context"]["current"], 2);
        assert_eq!(value["code"], "STORAGE_CONFLICT");
    }

    #[test]
    fn context_kinds_serialize_to_the_frozen_names() {
        let revision = DesktopError::from_code(ErrorCode::StorageConflict).with_context(
            ErrorContext::Revision {
                expected: 1,
                current: 2,
            },
        );
        let value = serde_json::to_value(&revision).unwrap();
        assert_eq!(value["context"]["kind"], "revision");
        assert_eq!(value["context"]["expected"], 1);
        assert_eq!(value["context"]["current"], 2);

        let config = DesktopError::from_code(ErrorCode::StorageConflict).with_context(
            ErrorContext::ConfigRevision {
                expected: 3,
                current: 4,
            },
        );
        let value = serde_json::to_value(&config).unwrap();
        assert_eq!(value["context"]["kind"], "config_revision");

        let task = DesktopError::from_code(ErrorCode::StorageConflict).with_context(
            ErrorContext::TaskInputChanged {
                task_id: "t".into(),
                attempt: 1,
                state: "running".into(),
                active_input_revision: "input-v1:sha256:a".into(),
                requested_input_revision: "input-v1:sha256:b".into(),
            },
        );
        let value = serde_json::to_value(&task).unwrap();
        assert_eq!(value["context"]["kind"], "task_input_changed");
        assert_eq!(value["context"]["taskId"], "t");

        let media = DesktopError::from_code(ErrorCode::InvalidInput).with_context(
            ErrorContext::MediaLimit {
                modality: "image".into(),
                model_key: "k".into(),
                limit: 16,
                actual: 17,
            },
        );
        let value = serde_json::to_value(&media).unwrap();
        assert_eq!(value["context"]["kind"], "media_limit");
    }

    #[test]
    fn detail_is_optional_and_defaults_absent() {
        let without = DesktopError::from_code(ErrorCode::ProviderError);
        assert_eq!(without.detail(), None);
        let with = DesktopError::new(
            ErrorCode::ProviderError,
            Some(ErrorDetail::ProviderNotConfigured),
            "需要重新配置 API Key",
        );
        assert_eq!(with.detail(), Some(ErrorDetail::ProviderNotConfigured));
        assert!(with.log_line().contains("detail=PROVIDER_NOT_CONFIGURED"));
    }
}
