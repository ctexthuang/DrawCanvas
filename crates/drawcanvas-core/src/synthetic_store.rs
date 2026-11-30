//! Stage-3 synthetic credential store (RAM only).
//!
//! Contract source: `docs/migration/core-contracts.md` §14.4.2 ("凭据边界") and
//! `docs/migration/stage3-review.md` §9.14.
//!
//! This store exists only for the isolated mock path and tests. It keeps
//! secrets in process memory, never writes them to disk, and does not claim to
//! be a real OS secure store or to survive a process restart. A real macOS
//! Keychain adapter remains a separate, later task; until then `run_mode=real`
//! is wired to [`UnavailableSecretStore`] so it fails closed instead of
//! pretending to have stored a key.

use crate::secret::{Secret, SecretRef, SecretScope, SecretStore, SecretStoreError};
use std::collections::BTreeMap;
use std::fmt;
use std::sync::Mutex;
use uuid::Uuid;

#[derive(Debug, Default)]
struct StoreFaults {
    unavailable: bool,
    fail_delete: bool,
    put_error: Option<SecretStoreError>,
    get_error: Option<SecretStoreError>,
}

/// Process-local, RAM-only [`SecretStore`] used by the mock path and tests.
///
/// Every `put` allocates a fresh generation reference; it never overwrites an
/// existing entry, so replacing a credential is always "publish new, then
/// delete the exact old reference".
#[derive(Default)]
pub(crate) struct SyntheticSecretStore {
    entries: Mutex<BTreeMap<String, Secret>>,
    faults: Mutex<StoreFaults>,
}

/// Safe Debug: entry count only. Reference keys and secret values are never
/// formatted, so an accidental `{:?}` cannot leak credential artifacts.
impl fmt::Debug for SyntheticSecretStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SyntheticSecretStore")
            .field("entries", &self.entries().len())
            .finish()
    }
}

impl SyntheticSecretStore {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    fn faults(&self) -> std::sync::MutexGuard<'_, StoreFaults> {
        self.faults
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn entries(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, Secret>> {
        self.entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    #[cfg(test)]
    pub(crate) fn with_faults(unavailable: bool, fail_delete: bool) -> Self {
        let store = Self::default();
        {
            let mut faults = store.faults();
            faults.unavailable = unavailable;
            faults.fail_delete = fail_delete;
        }
        store
    }

    #[cfg(test)]
    pub(crate) fn with_put_error(error: SecretStoreError) -> Self {
        let store = Self::default();
        store.faults().put_error = Some(error);
        store
    }

    #[cfg(test)]
    pub(crate) fn with_get_error(error: SecretStoreError) -> Self {
        let store = Self::default();
        store.faults().get_error = Some(error);
        store
    }

    /// Number of live entries. Tests only; never exposed through the API.
    #[cfg(test)]
    pub(crate) fn entry_count(&self) -> usize {
        self.entries().len()
    }

    #[cfg(test)]
    pub(crate) fn clear_delete_fault(&self) {
        self.faults().fail_delete = false;
    }
}

impl SecretStore for SyntheticSecretStore {
    fn put(&self, scope: &SecretScope, secret: &Secret) -> Result<SecretRef, SecretStoreError> {
        {
            let faults = self.faults();
            if faults.unavailable {
                return Err(SecretStoreError::Unavailable);
            }
            if let Some(error) = faults.put_error {
                return Err(error);
            }
        }
        if secret.is_empty() {
            return Err(SecretStoreError::InvalidRef);
        }
        let reference = SecretRef::new(format!("{}/{}", scope.namespace(), Uuid::new_v4()))
            .map_err(|_| SecretStoreError::InvalidRef)?;
        self.entries().insert(
            reference.as_str().to_string(),
            Secret::new(secret.expose_for_authorization()),
        );
        Ok(reference)
    }

    fn get(&self, reference: &SecretRef) -> Result<Secret, SecretStoreError> {
        {
            let faults = self.faults();
            if faults.unavailable {
                return Err(SecretStoreError::Unavailable);
            }
            if let Some(error) = faults.get_error {
                return Err(error);
            }
        }
        self.entries()
            .get(reference.as_str())
            .map(|secret| Secret::new(secret.expose_for_authorization()))
            .ok_or(SecretStoreError::NotFound)
    }

    fn delete(&self, reference: &SecretRef) -> Result<(), SecretStoreError> {
        {
            let faults = self.faults();
            if faults.unavailable || faults.fail_delete {
                return Err(SecretStoreError::Unavailable);
            }
        }
        if self.entries().remove(reference.as_str()).is_some() {
            Ok(())
        } else {
            Err(SecretStoreError::NotFound)
        }
    }
}

/// Fail-closed store for `run_mode=real` until the real OS store lands.
#[derive(Debug, Default)]
pub(crate) struct UnavailableSecretStore;

impl SecretStore for UnavailableSecretStore {
    fn put(&self, _scope: &SecretScope, _secret: &Secret) -> Result<SecretRef, SecretStoreError> {
        Err(SecretStoreError::Unavailable)
    }

    fn get(&self, _reference: &SecretRef) -> Result<Secret, SecretStoreError> {
        Err(SecretStoreError::Unavailable)
    }

    fn delete(&self, _reference: &SecretRef) -> Result<(), SecretStoreError> {
        Err(SecretStoreError::Unavailable)
    }
}
