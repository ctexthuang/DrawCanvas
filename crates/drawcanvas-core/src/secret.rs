//! Credential boundary: redaction, namespace, and resolution semantics.
//!
//! Contract source: `docs/migration/core-contracts.md` §8 (plan D5/D11).
//!
//! Stage-2 scope and known gaps:
//! - No OS keychain implementation and no third-party crypto. [`SecretStore`]
//!   is the boundary that a platform adapter must implement in stage 3.
//! - The legacy `encryptedApiKey` field is read as an opaque *fallback copy*
//!   only. This module never decrypts it and never writes it.
//! - Plaintext [`Secret`] values are not zeroized on drop (no dependency yet);
//!   that decision, and the OS store choice, must be reviewed before stage 3.
//! - `has_api_key` here means "a native secret reference exists", not "the
//!   secret is valid"; callers still resolve and handle failures.

use crate::error::{DesktopError, DesktopResult, ErrorCode, ErrorDetail};
use std::fmt;

/// An API key or bearer token in memory. Never formats its value.
pub struct Secret(String);

impl Secret {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The only accessor intended for request construction. Callers must not
    /// log, serialize, or persist the returned value.
    pub fn expose_for_authorization(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret([REDACTED])")
    }
}

impl fmt::Display for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

/// Opaque, non-sensitive reference stored in native configuration.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SecretRef(String);

impl SecretRef {
    pub fn new(value: impl Into<String>) -> DesktopResult<Self> {
        let value = value.into();
        let valid = !value.is_empty()
            && value.len() <= 300
            && value
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '/' | '_' | '-' | '.' | ':'));
        if !valid {
            return Err(DesktopError::new(
                ErrorCode::InvalidInput,
                None,
                "凭据引用格式无效",
            ));
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Namespace for OS secure storage: application identity + data-root identity +
/// provider id (plan D13). `root_id` must be an opaque, non-path identifier
/// derived by the caller (e.g. a SHA-256 of the canonical root in stage 3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecretScope {
    app_identity: String,
    root_id: String,
    provider_id: String,
}

impl SecretScope {
    pub fn new(
        app_identity: impl Into<String>,
        root_id: impl Into<String>,
        provider_id: impl Into<String>,
    ) -> DesktopResult<Self> {
        let app_identity = app_identity.into();
        let root_id = root_id.into();
        let provider_id = provider_id.into();
        for (label, value) in [
            ("应用身份", app_identity.as_str()),
            ("数据根标识", root_id.as_str()),
            ("服务商标识", provider_id.as_str()),
        ] {
            if !is_valid_component(value) {
                return Err(DesktopError::new(
                    ErrorCode::InvalidInput,
                    None,
                    format!("{label}不能用作安全存储命名空间"),
                ));
            }
        }
        Ok(Self {
            app_identity,
            root_id,
            provider_id,
        })
    }

    pub fn namespace(&self) -> String {
        format!(
            "{}/{}/{}",
            self.app_identity, self.root_id, self.provider_id
        )
    }

    pub fn provider_id(&self) -> &str {
        &self.provider_id
    }
}

fn is_valid_component(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.' | ':'))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretStoreError {
    /// OS secure storage is not available (maps to ENCRYPTION_UNAVAILABLE).
    Unavailable,
    /// No entry exists for the reference.
    NotFound,
    /// Entry exists but cannot be decrypted/decoded.
    DecryptFailed,
    /// Reference is structurally invalid for this store.
    InvalidRef,
}

impl fmt::Display for SecretStoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SecretStoreError::Unavailable => f.write_str("secure storage unavailable"),
            SecretStoreError::NotFound => f.write_str("secret not found"),
            SecretStoreError::DecryptFailed => f.write_str("secret decrypt failed"),
            SecretStoreError::InvalidRef => f.write_str("invalid secret reference"),
        }
    }
}

/// Platform credential adapter boundary. Implementations must store ciphertext
/// (never plaintext) and must not log secret values.
pub trait SecretStore {
    fn put(&self, scope: &SecretScope, secret: &Secret) -> Result<SecretRef, SecretStoreError>;
    fn get(&self, reference: &SecretRef) -> Result<Secret, SecretStoreError>;
    fn delete(&self, reference: &SecretRef) -> Result<(), SecretStoreError>;
}

/// The non-sensitive projection read from `model-config.json`.
///
/// `Debug` is implemented manually: the legacy ciphertext is a credential
/// artifact and must not appear in logs, even though it is not plaintext.
#[derive(Clone, PartialEq, Eq)]
pub struct ProviderCredential {
    provider_id: String,
    /// Old Electron `encryptedApiKey`; opaque, never decrypted or overwritten.
    legacy_encrypted_api_key: Option<String>,
    /// Native secure-store reference; the only usable credential source.
    native_secret_ref: Option<SecretRef>,
}

impl fmt::Debug for ProviderCredential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProviderCredential")
            .field("provider_id", &self.provider_id)
            .field(
                "legacy_encrypted_api_key",
                &self.legacy_encrypted_api_key.as_ref().map(|_| "[REDACTED]"),
            )
            .field("native_secret_ref", &self.native_secret_ref)
            .finish()
    }
}

impl ProviderCredential {
    pub fn new(
        provider_id: impl Into<String>,
        legacy_encrypted_api_key: Option<String>,
        native_secret_ref: Option<SecretRef>,
    ) -> Self {
        Self {
            provider_id: provider_id.into(),
            legacy_encrypted_api_key,
            native_secret_ref,
        }
    }

    pub fn provider_id(&self) -> &str {
        &self.provider_id
    }

    pub fn legacy_encrypted_api_key(&self) -> Option<&str> {
        self.legacy_encrypted_api_key.as_deref()
    }

    pub fn native_secret_ref(&self) -> Option<&SecretRef> {
        self.native_secret_ref.as_ref()
    }

    /// `hasApiKey` for the UI: true only when a native reference exists.
    /// A legacy ciphertext alone is not a usable credential (core-contracts
    /// §8.2); the UI must ask the user to reconfigure.
    pub fn has_usable_api_key(&self) -> bool {
        self.native_secret_ref.is_some()
    }

    /// Resolve the credential for an outgoing request.
    ///
    /// Never attempts to decrypt `encryptedApiKey`: when only the legacy copy
    /// exists, this returns PROVIDER_NOT_CONFIGURED immediately.
    pub fn resolve_secret(&self, store: &dyn SecretStore) -> DesktopResult<Secret> {
        let Some(reference) = &self.native_secret_ref else {
            return Err(DesktopError::new(
                ErrorCode::ProviderError,
                Some(ErrorDetail::ProviderNotConfigured),
                "需要重新配置 API Key",
            ));
        };

        match store.get(reference) {
            Ok(secret) if !secret.is_empty() => Ok(secret),
            Ok(_) => Err(DesktopError::new(
                ErrorCode::ProviderError,
                Some(ErrorDetail::KeyDecryptFailed),
                "已保存的 API Key 无法解密，请重新保存",
            )),
            Err(SecretStoreError::DecryptFailed) => Err(DesktopError::new(
                ErrorCode::ProviderError,
                Some(ErrorDetail::KeyDecryptFailed),
                "已保存的 API Key 无法解密，请重新保存",
            )),
            Err(SecretStoreError::NotFound | SecretStoreError::InvalidRef) => {
                Err(DesktopError::new(
                    ErrorCode::ProviderError,
                    Some(ErrorDetail::ProviderNotConfigured),
                    "需要重新配置 API Key",
                ))
            }
            Err(SecretStoreError::Unavailable) => {
                Err(DesktopError::from_code(ErrorCode::EncryptionUnavailable))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct SyntheticStore {
        entries: Mutex<HashMap<String, String>>,
        gets: AtomicUsize,
        fail: Option<SecretStoreError>,
    }

    impl SyntheticStore {
        fn new() -> Self {
            Self {
                entries: Mutex::new(HashMap::new()),
                gets: AtomicUsize::new(0),
                fail: None,
            }
        }

        fn failing(fail: SecretStoreError) -> Self {
            Self {
                entries: Mutex::new(HashMap::new()),
                gets: AtomicUsize::new(0),
                fail: Some(fail),
            }
        }
    }

    impl SecretStore for SyntheticStore {
        fn put(&self, scope: &SecretScope, secret: &Secret) -> Result<SecretRef, SecretStoreError> {
            let reference = SecretRef::new(format!("{}/api-key", scope.namespace()))
                .map_err(|_| SecretStoreError::InvalidRef)?;
            self.entries.lock().unwrap().insert(
                reference.as_str().to_string(),
                secret.expose_for_authorization().to_string(),
            );
            Ok(reference)
        }

        fn get(&self, reference: &SecretRef) -> Result<Secret, SecretStoreError> {
            self.gets.fetch_add(1, Ordering::SeqCst);
            if let Some(failure) = self.fail {
                return Err(failure);
            }
            self.entries
                .lock()
                .unwrap()
                .get(reference.as_str())
                .map(|value| Secret::new(value.clone()))
                .ok_or(SecretStoreError::NotFound)
        }

        fn delete(&self, reference: &SecretRef) -> Result<(), SecretStoreError> {
            self.entries
                .lock()
                .unwrap()
                .remove(reference.as_str())
                .map(|_| ())
                .ok_or(SecretStoreError::NotFound)
        }
    }

    const TEST_SECRET: &str = "sk-test-SYNTHETIC-DO-NOT-USE";

    #[test]
    fn secret_never_formats_its_value() {
        let secret = Secret::new(TEST_SECRET);
        assert_eq!(format!("{secret:?}"), "Secret([REDACTED])");
        assert_eq!(format!("{secret}"), "[REDACTED]");
        assert_eq!(secret.expose_for_authorization(), TEST_SECRET);
    }

    #[test]
    fn namespace_contains_identity_root_and_provider_only() {
        let scope = SecretScope::new(
            crate::APP_IDENTITY,
            "root-0123456789abcdef",
            "fixture-provider",
        )
        .unwrap();
        assert_eq!(
            scope.namespace(),
            "com.ctexthuang.drawcanvas.native-preview/root-0123456789abcdef/fixture-provider"
        );
        assert!(SecretScope::new("app", "", "provider").is_err());
        assert!(SecretScope::new("app", "root", "../../escape").is_err());
    }

    #[test]
    fn legacy_ciphertext_alone_is_not_a_credential() {
        let store = SyntheticStore::new();
        let credential = ProviderCredential::new(
            "fixture-provider",
            Some("BASE64_TEST_ONLY_CIPHERTEXT".to_string()),
            None,
        );
        assert!(!credential.has_usable_api_key());
        let error = credential.resolve_secret(&store).unwrap_err();
        assert_eq!(error.code(), ErrorCode::ProviderError);
        assert_eq!(error.detail(), Some(ErrorDetail::ProviderNotConfigured));
        assert_eq!(
            store.gets.load(Ordering::SeqCst),
            0,
            "legacy ciphertext must never be decrypted"
        );
        assert_eq!(
            credential.legacy_encrypted_api_key(),
            Some("BASE64_TEST_ONLY_CIPHERTEXT")
        );
        let debug = format!("{credential:?}");
        assert!(
            !debug.contains("BASE64_TEST_ONLY_CIPHERTEXT"),
            "legacy ciphertext leaked through Debug: {debug}"
        );
        assert!(debug.contains("[REDACTED]"));
    }

    #[test]
    fn native_reference_resolves_and_survives_round_trip() {
        let store = SyntheticStore::new();
        let scope =
            SecretScope::new(crate::APP_IDENTITY, "fixture-root", "fixture-provider").unwrap();
        let secret = Secret::new(TEST_SECRET);
        let reference = store.put(&scope, &secret).unwrap();

        let credential = ProviderCredential::new(
            "fixture-provider",
            Some("LEGACY-UNUSED-CIPHERTEXT".to_string()),
            Some(reference),
        );
        assert!(credential.has_usable_api_key());
        let resolved = credential.resolve_secret(&store).unwrap();
        assert_eq!(resolved.expose_for_authorization(), TEST_SECRET);

        let debug = format!("{credential:?}");
        assert!(
            !debug.contains(TEST_SECRET),
            "credential debug leaked secret"
        );
    }

    #[test]
    fn decrypt_failure_maps_to_key_decrypt_failed() {
        let store = SyntheticStore::failing(SecretStoreError::DecryptFailed);
        let reference = SecretRef::new("app/root/provider/api-key").unwrap();
        let credential = ProviderCredential::new("fixture-provider", None, Some(reference));
        let error = credential.resolve_secret(&store).unwrap_err();
        assert_eq!(error.code(), ErrorCode::ProviderError);
        assert_eq!(error.detail(), Some(ErrorDetail::KeyDecryptFailed));
        assert!(!error.message().contains(TEST_SECRET));
    }

    #[test]
    fn missing_store_entry_maps_to_not_configured() {
        let store = SyntheticStore::failing(SecretStoreError::NotFound);
        let reference = SecretRef::new("app/root/provider/api-key").unwrap();
        let credential = ProviderCredential::new("fixture-provider", None, Some(reference));
        let error = credential.resolve_secret(&store).unwrap_err();
        assert_eq!(error.detail(), Some(ErrorDetail::ProviderNotConfigured));
    }

    #[test]
    fn unavailable_store_maps_to_encryption_unavailable() {
        let store = SyntheticStore::failing(SecretStoreError::Unavailable);
        let reference = SecretRef::new("app/root/provider/api-key").unwrap();
        let credential = ProviderCredential::new("fixture-provider", None, Some(reference));
        let error = credential.resolve_secret(&store).unwrap_err();
        assert_eq!(error.code(), ErrorCode::EncryptionUnavailable);
        assert_eq!(error.detail(), None);
    }
}
