//! Runtime dependencies for `CoreApp`: clock, file storage and the default
//! implementations. Tests inject deterministic clocks and fault-injecting
//! storage through the crate-private constructor.

#![allow(dead_code)]

use crate::atomic::{AtomicWriteError, NewWriteError, WritePolicy};
use crate::layout::NativeLayout;
use crate::managed::{DirectoryListing, ManagedDirectory, ManagedFile, ManagedRoot};
use std::io;
use std::path::Path;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

pub(crate) trait Clock: Send + Sync {
    /// Wall-clock RFC3339 for persisted display fields only.
    fn now(&self) -> String;

    /// Monotonic milliseconds for execution, deadline and confirmation
    /// decisions. Never derive this from a UTC string.
    fn monotonic_ms(&self) -> u64;
}

#[derive(Debug, Default)]
pub(crate) struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> String {
        let duration = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        format_rfc3339_millis(duration.as_millis() as i64)
    }

    fn monotonic_ms(&self) -> u64 {
        static ORIGIN: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
        let origin = ORIGIN.get_or_init(std::time::Instant::now);
        u64::try_from(origin.elapsed().as_millis()).unwrap_or(u64::MAX)
    }
}

pub(crate) fn format_rfc3339_millis(unix_millis: i64) -> String {
    let seconds = unix_millis.div_euclid(1000);
    let millis = unix_millis.rem_euclid(1000);
    let days = seconds.div_euclid(86_400);
    let day_seconds = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let hour = day_seconds / 3600;
    let minute = (day_seconds % 3600) / 60;
    let second = day_seconds % 60;
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z")
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    (y + i64::from(m <= 2), m as u32, d as u32)
}

pub(crate) trait Storage: Send + Sync {
    /// Remove only one managed project whose bytes still match confirmation.
    /// `None` confirms an already absent entry, never removes a newly present one.
    fn remove_document(
        &self,
        _file: &ManagedFile,
        _expected: Option<&[u8]>,
    ) -> Result<(), AtomicWriteError> {
        Err(AtomicWriteError::BeforeReplace(io::Error::new(
            io::ErrorKind::Unsupported,
            "存储未提供项目删除能力",
        )))
    }

    fn export_document(&self, _path: &Path, _bytes: &[u8]) -> Result<(), AtomicWriteError> {
        Err(AtomicWriteError::BeforeReplace(io::Error::new(
            io::ErrorKind::Unsupported,
            "存储未提供文件导出能力",
        )))
    }

    fn list_files(
        &self,
        _directory: ManagedDirectory,
        _max_entries: usize,
    ) -> io::Result<DirectoryListing> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "存储未提供目录读取能力",
        ))
    }

    /// Bounded read of one managed file through its anchored directory.
    fn read_bounded(&self, file: &ManagedFile, max_bytes: u64) -> io::Result<Vec<u8>>;

    /// Whether a regular file with this name exists (symlinks are not counted).
    fn exists(&self, file: &ManagedFile) -> bool;

    fn write_atomic(
        &self,
        file: &ManagedFile,
        bytes: &[u8],
        policy: WritePolicy,
    ) -> Result<(), AtomicWriteError>;

    fn write_new(
        &self,
        file: &ManagedFile,
        bytes: &[u8],
        policy: WritePolicy,
    ) -> Result<(), NewWriteError>;

    /// Confirm that an existing managed file and its directory are durable.
    /// "The file exists and the bytes match" is not enough: an earlier
    /// `AfterReplace` publish may never have reached stable storage.
    fn confirm_durable(&self, file: &ManagedFile) -> io::Result<()>;
}

/// Default storage backed by the directory-handle anchored [`ManagedRoot`].
pub(crate) struct FileStorage {
    root: ManagedRoot,
}

impl FileStorage {
    pub(crate) fn open(layout: &NativeLayout) -> io::Result<Self> {
        Ok(Self {
            root: ManagedRoot::open(layout)?,
        })
    }

    #[cfg(test)]
    pub(crate) fn open_with_hooks(
        layout: &NativeLayout,
        hooks: crate::managed::TestHooks,
    ) -> io::Result<Self> {
        Ok(Self {
            root: ManagedRoot::open_with_hooks(layout, hooks)?,
        })
    }
}

impl Storage for FileStorage {
    fn remove_document(
        &self,
        file: &ManagedFile,
        expected: Option<&[u8]>,
    ) -> Result<(), AtomicWriteError> {
        self.root.remove_document(file, expected)
    }

    fn export_document(&self, path: &Path, bytes: &[u8]) -> Result<(), AtomicWriteError> {
        self.root.export_document(path, bytes)
    }

    fn list_files(
        &self,
        directory: ManagedDirectory,
        max_entries: usize,
    ) -> io::Result<DirectoryListing> {
        self.root.list_files(directory, max_entries)
    }

    fn read_bounded(&self, file: &ManagedFile, max_bytes: u64) -> io::Result<Vec<u8>> {
        self.root.read_file(file, max_bytes)
    }

    fn exists(&self, file: &ManagedFile) -> bool {
        self.root.exists(file)
    }

    fn write_atomic(
        &self,
        file: &ManagedFile,
        bytes: &[u8],
        policy: WritePolicy,
    ) -> Result<(), AtomicWriteError> {
        self.root.write_atomic(file, bytes, policy)
    }

    fn write_new(
        &self,
        file: &ManagedFile,
        bytes: &[u8],
        policy: WritePolicy,
    ) -> Result<(), NewWriteError> {
        self.root.write_new(file, bytes, policy)
    }

    fn confirm_durable(&self, file: &ManagedFile) -> io::Result<()> {
        self.root.confirm_durable(file)
    }
}

pub(crate) type SharedClock = Arc<dyn Clock>;
pub(crate) type SharedStorage = Arc<dyn Storage>;
