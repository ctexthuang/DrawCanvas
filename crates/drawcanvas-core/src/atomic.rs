//! Atomic JSON file writes and in-process serialization.
//!
//! Contract source: `docs/migration/core-contracts.md` §9.1/§9.2.
//!
//! Behavior kept from the Electron implementation:
//! - create parent directories;
//! - write to a dot-prefixed temp file in the same directory;
//! - `0600` file mode on Unix;
//! - `rename` over the target (atomic on the same filesystem);
//! - remove the temp file when a failure happens before rename;
//! - one in-process writer per file path.
//!
//! Failure after `rename` is reported as [`AtomicWriteError::AfterReplace`]:
//! the new content is already visible, only directory durability is uncertain.
//! Callers must not report "old content unchanged" in that case.
//!
//! Deliberate gap vs. the contract's open decision: the Electron code did not
//! fsync. [`WritePolicy::default`] therefore matches legacy behavior; callers
//! can opt into [`WritePolicy::DURABLE`] and the choice must be reviewed before
//! stage 3 (see `docs/migration/platform-spikes.md`).

use std::collections::HashMap;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// fsync behavior for one atomic write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WritePolicy {
    /// `sync_all` the temp file before rename.
    pub fsync_file: bool,
    /// `sync_all` the parent directory after rename (Unix only).
    pub fsync_directory: bool,
}

impl WritePolicy {
    /// Matches the current Electron implementation: no fsync.
    pub const LEGACY_COMPATIBLE: Self = Self {
        fsync_file: false,
        fsync_directory: false,
    };
    /// Crash-durable variant for the review decision; slower by definition.
    pub const DURABLE: Self = Self {
        fsync_file: true,
        fsync_directory: true,
    };
}

impl Default for WritePolicy {
    fn default() -> Self {
        Self::LEGACY_COMPATIBLE
    }
}

/// Failure of an atomic write.
///
/// [`AtomicWriteError::BeforeReplace`] means the target still has its previous
/// content (or did not exist). [`AtomicWriteError::AfterReplace`] means the
/// rename already published the new content and only the directory fsync
/// failed; the target is **not** unchanged, its durability is uncertain.
#[derive(Debug)]
pub enum AtomicWriteError {
    BeforeReplace(io::Error),
    AfterReplace(io::Error),
}

impl AtomicWriteError {
    /// True when the rename succeeded and the new content is already visible.
    pub fn target_replaced(&self) -> bool {
        matches!(self, AtomicWriteError::AfterReplace(_))
    }

    pub fn io_error(&self) -> &io::Error {
        match self {
            AtomicWriteError::BeforeReplace(error) | AtomicWriteError::AfterReplace(error) => error,
        }
    }

    pub fn kind(&self) -> io::ErrorKind {
        self.io_error().kind()
    }

    pub fn into_io_error(self) -> io::Error {
        match self {
            AtomicWriteError::BeforeReplace(error) | AtomicWriteError::AfterReplace(error) => error,
        }
    }
}

impl fmt::Display for AtomicWriteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AtomicWriteError::BeforeReplace(error) => {
                write!(f, "atomic write failed before replacing target: {error}")
            }
            AtomicWriteError::AfterReplace(error) => write!(
                f,
                "atomic write replaced target but directory sync failed: {error}"
            ),
        }
    }
}

impl std::error::Error for AtomicWriteError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(self.io_error())
    }
}

impl From<io::Error> for AtomicWriteError {
    fn from(error: io::Error) -> Self {
        AtomicWriteError::BeforeReplace(error)
    }
}

/// Atomically replace `path` with `bytes`.
pub fn write_atomic(
    path: &Path,
    bytes: &[u8],
    policy: WritePolicy,
) -> Result<(), AtomicWriteError> {
    write_atomic_with(path, policy, |file| file.write_all(bytes))
}

/// Same as [`write_atomic`], but lets a fault-injection test provide the writer
/// that fills the temp file. A failure from `fill` keeps the target unchanged.
pub fn write_atomic_with<F>(
    path: &Path,
    policy: WritePolicy,
    fill: F,
) -> Result<(), AtomicWriteError>
where
    F: FnOnce(&mut File) -> io::Result<()>,
{
    write_atomic_with_sync(path, policy, fill, sync_directory)
}

fn write_atomic_with_sync<F, S>(
    path: &Path,
    policy: WritePolicy,
    fill: F,
    sync_dir: S,
) -> Result<(), AtomicWriteError>
where
    F: FnOnce(&mut File) -> io::Result<()>,
    S: FnOnce(&Path) -> io::Result<()>,
{
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty());
    let parent = parent
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "target path has no parent"))?;
    ensure_dir(parent)?;

    let temp_path = temp_path(parent);
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temp_path)?;

    let filled = (|| -> io::Result<()> {
        fill(&mut file)?;
        file.flush()?;
        if policy.fsync_file {
            file.sync_all()?;
        }
        Ok(())
    })();
    // Windows refuses to rename a file that is still open; always close first.
    drop(file);

    let mut replaced = false;
    let result = filled
        .map_err(AtomicWriteError::BeforeReplace)
        .and_then(|()| {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&temp_path, fs::Permissions::from_mode(0o600))
                    .map_err(AtomicWriteError::BeforeReplace)?;
            }
            fs::rename(&temp_path, path).map_err(AtomicWriteError::BeforeReplace)?;
            replaced = true;
            if policy.fsync_directory {
                sync_dir(parent).map_err(AtomicWriteError::AfterReplace)?;
            }
            Ok(())
        });

    if result.is_err() && !replaced {
        // Failure before rename: best effort cleanup, target keeps old content.
        let _ = fs::remove_file(&temp_path);
    }
    result
}

/// Failure of a create-new publish.
///
/// `AlreadyExists` means the target was already present and its content was
/// left untouched. `BeforeReplace` means the target was not created.
/// `AfterReplace` means the hard-link publish became visible and only the
/// directory fsync failed.
#[derive(Debug)]
pub enum NewWriteError {
    AlreadyExists,
    BeforeReplace(io::Error),
    AfterReplace(io::Error),
}

impl NewWriteError {
    pub fn target_replaced(&self) -> bool {
        matches!(self, NewWriteError::AfterReplace(_))
    }

    pub fn io_error(&self) -> Option<&io::Error> {
        match self {
            NewWriteError::AlreadyExists => None,
            NewWriteError::BeforeReplace(error) | NewWriteError::AfterReplace(error) => Some(error),
        }
    }
}

impl fmt::Display for NewWriteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NewWriteError::AlreadyExists => f.write_str("target already exists"),
            NewWriteError::BeforeReplace(error) => {
                write!(f, "create-new publish failed before target: {error}")
            }
            NewWriteError::AfterReplace(error) => write!(
                f,
                "create-new publish made target visible but directory sync failed: {error}"
            ),
        }
    }
}

impl std::error::Error for NewWriteError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.io_error().map(|error| error as _)
    }
}

/// Atomically create `path` with `bytes` without ever overwriting an existing
/// target. The temp file is hard-linked into place; `hard_link` fails with
/// `AlreadyExists` instead of replacing the target.
pub fn write_new_atomic(
    path: &Path,
    bytes: &[u8],
    policy: WritePolicy,
) -> Result<(), NewWriteError> {
    write_new_atomic_with(path, policy, |file| file.write_all(bytes), sync_directory)
}

fn write_new_atomic_with<F, S>(
    path: &Path,
    policy: WritePolicy,
    fill: F,
    sync_dir: S,
) -> Result<(), NewWriteError>
where
    F: FnOnce(&mut File) -> io::Result<()>,
    S: FnOnce(&Path) -> io::Result<()>,
{
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty());
    let parent = parent.ok_or_else(|| {
        NewWriteError::BeforeReplace(io::Error::new(
            io::ErrorKind::InvalidInput,
            "target path has no parent",
        ))
    })?;
    ensure_dir(parent).map_err(NewWriteError::BeforeReplace)?;

    let temp_path = temp_path(parent);
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(&temp_path)
        .map_err(NewWriteError::BeforeReplace)?;

    let filled = (|| -> io::Result<()> {
        fill(&mut file)?;
        file.flush()?;
        if policy.fsync_file {
            file.sync_all()?;
        }
        Ok(())
    })();
    drop(file);

    if let Err(error) = filled {
        let _ = fs::remove_file(&temp_path);
        return Err(NewWriteError::BeforeReplace(error));
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Err(error) = fs::set_permissions(&temp_path, fs::Permissions::from_mode(0o600)) {
            let _ = fs::remove_file(&temp_path);
            return Err(NewWriteError::BeforeReplace(error));
        }
    }

    match fs::hard_link(&temp_path, path) {
        Ok(()) => {
            let _ = fs::remove_file(&temp_path);
            if policy.fsync_directory {
                sync_dir(parent).map_err(NewWriteError::AfterReplace)?;
            }
            Ok(())
        }
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            let _ = fs::remove_file(&temp_path);
            Err(NewWriteError::AlreadyExists)
        }
        Err(error) => {
            let _ = fs::remove_file(&temp_path);
            Err(NewWriteError::BeforeReplace(error))
        }
    }
}

fn ensure_dir(dir: &Path) -> io::Result<()> {
    if dir.is_dir() {
        return Ok(());
    }
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(dir)
}

fn temp_path(parent: &Path) -> PathBuf {
    let pid = std::process::id();
    let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    parent.join(format!(".{pid}-{seq}-{nanos}.tmp"))
}

#[cfg(unix)]
pub(crate) fn sync_directory(dir: &Path) -> io::Result<()> {
    File::open(dir)?.sync_all()
}

#[cfg(not(unix))]
pub(crate) fn sync_directory(dir: &Path) -> io::Result<()> {
    // Windows has no portable directory fsync. Report the missing durability
    // guarantee instead of pretending the write is Synced.
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        format!("directory fsync is unavailable for {}", dir.display()),
    ))
}

/// Serializes writes to the same path within one process.
///
/// This is the Rust counterpart of `JsonFileStore`'s per-file Promise queue.
/// It does not provide a cross-process lock; single-writer-per-data-root remains
/// an application invariant (core-contracts I1).
#[derive(Debug, Default)]
pub struct SerialWriter {
    locks: Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>,
}

impl SerialWriter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Write `bytes` to `path` while holding that path's lock.
    pub fn write(
        &self,
        path: &Path,
        bytes: &[u8],
        policy: WritePolicy,
    ) -> Result<(), AtomicWriteError> {
        let key = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
        let lock = {
            let mut locks = self
                .locks
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            locks
                .entry(key)
                .or_insert_with(|| Arc::new(Mutex::new(())))
                .clone()
        };
        let _guard = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        write_atomic(path, bytes, policy)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::thread;

    fn unique_test_dir(name: &str) -> PathBuf {
        let base = std::env::temp_dir().join(format!(
            "drawcanvas-core-atomic-{}-{}",
            std::process::id(),
            name
        ));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).expect("create test dir");
        base
    }

    #[test]
    fn replaces_target_and_writes_atomically() {
        let dir = unique_test_dir("replace");
        let target = dir.join("data.json");
        write_atomic(&target, b"{\"value\":\"old\"}\n", WritePolicy::default()).unwrap();
        write_atomic(&target, b"{\"value\":\"new\"}\n", WritePolicy::default()).unwrap();
        assert_eq!(
            fs::read_to_string(&target).unwrap(),
            "{\"value\":\"new\"}\n"
        );
        let leftovers: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "temp files left: {leftovers:?}");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn target_file_mode_is_0600() {
        use std::os::unix::fs::PermissionsExt;
        let dir = unique_test_dir("mode");
        let target = dir.join("data.json");
        write_atomic(&target, b"{}\n", WritePolicy::default()).unwrap();
        let mode = fs::metadata(&target).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn failed_write_keeps_old_target_and_cleans_temp() {
        let dir = unique_test_dir("fault");
        let target = dir.join("data.json");
        write_atomic(&target, b"old-content\n", WritePolicy::default()).unwrap();

        let error = write_atomic_with(&target, WritePolicy::default(), |file| {
            file.write_all(b"partial-new-content")?;
            Err(io::Error::other("injected failure"))
        })
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Other);
        assert!(
            !error.target_replaced(),
            "failure before rename must report target unchanged"
        );

        assert_eq!(fs::read_to_string(&target).unwrap(), "old-content\n");
        let leftovers: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "temp files left: {leftovers:?}");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn directory_sync_failure_reports_replaced_target() {
        let dir = unique_test_dir("after-replace");
        let target = dir.join("data.json");
        write_atomic(&target, b"old-content\n", WritePolicy::default()).unwrap();

        let error = write_atomic_with_sync(
            &target,
            WritePolicy::DURABLE,
            |file| file.write_all(b"new-content\n"),
            |_| Err(io::Error::other("injected directory sync failure")),
        )
        .unwrap_err();
        assert!(
            error.target_replaced(),
            "directory sync failure happens after rename"
        );
        assert_eq!(error.kind(), io::ErrorKind::Other);
        assert_eq!(fs::read_to_string(&target).unwrap(), "new-content\n");

        let leftovers: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "temp files left: {leftovers:?}");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn create_new_publish_never_overwrites() {
        let dir = unique_test_dir("create-new");
        let target = dir.join("first.drawcanvas");
        write_new_atomic(&target, b"first\n", WritePolicy::DURABLE).unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"first\n");

        let error = write_new_atomic(&target, b"second\n", WritePolicy::DURABLE).unwrap_err();
        assert!(matches!(error, NewWriteError::AlreadyExists));
        assert_eq!(fs::read(&target).unwrap(), b"first\n");
        let leftovers: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "temp files left: {leftovers:?}");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn create_new_failure_leaves_no_target() {
        let dir = unique_test_dir("create-new-failure");
        let target = dir.join("first.drawcanvas");
        let error = write_new_atomic_with(
            &target,
            WritePolicy::DURABLE,
            |file| {
                file.write_all(b"partial")?;
                Err(io::Error::other("injected failure"))
            },
            |_| Ok(()),
        )
        .unwrap_err();
        assert!(matches!(error, NewWriteError::BeforeReplace(_)));
        assert!(!target.exists());
        let leftovers: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "temp files left: {leftovers:?}");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn create_new_directory_sync_failure_reports_replaced() {
        let dir = unique_test_dir("create-new-after-replace");
        let target = dir.join("first.drawcanvas");
        let error = write_new_atomic_with(
            &target,
            WritePolicy::DURABLE,
            |file| file.write_all(b"new\n"),
            |_| Err(io::Error::other("injected directory sync failure")),
        )
        .unwrap_err();
        assert!(matches!(error, NewWriteError::AfterReplace(_)));
        assert_eq!(fs::read(&target).unwrap(), b"new\n");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn durable_policy_also_replaces_target() {
        let dir = unique_test_dir("durable");
        let target = dir.join("data.json");
        write_atomic(&target, b"first\n", WritePolicy::DURABLE).unwrap();
        write_atomic(&target, b"second\n", WritePolicy::DURABLE).unwrap();
        assert_eq!(fs::read_to_string(&target).unwrap(), "second\n");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn serial_writer_keeps_concurrent_writes_whole() {
        let dir = unique_test_dir("serial");
        let target = dir.join("data.json");
        let writer = Arc::new(SerialWriter::new());
        let (tx, rx) = mpsc::channel();

        let mut handles = Vec::new();
        for thread_index in 0..8 {
            let writer = Arc::clone(&writer);
            let target = target.clone();
            let tx = tx.clone();
            handles.push(thread::spawn(move || {
                for write_index in 0..20 {
                    let payload = format!(
                        "{{\"thread\":{thread_index},\"write\":{write_index},\"pad\":\"{}\"}}\n",
                        "x".repeat(2048)
                    );
                    writer
                        .write(&target, payload.as_bytes(), WritePolicy::default())
                        .expect("serial write");
                }
                tx.send(()).unwrap();
            }));
        }
        drop(tx);
        for _ in 0..8 {
            rx.recv().unwrap();
        }
        for handle in handles {
            handle.join().unwrap();
        }

        let bytes = fs::read(&target).unwrap();
        let text = std::str::from_utf8(&bytes).unwrap();
        assert!(text.starts_with('{') && text.ends_with("}\n"));
        assert!(
            text.contains("\"pad\":\""),
            "file was overwritten mid-write"
        );
        let leftovers: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "temp files left: {leftovers:?}");
        fs::remove_dir_all(&dir).unwrap();
    }
}
