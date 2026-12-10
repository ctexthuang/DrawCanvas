//! B1: directory-handle anchored managed storage.
//!
//! Every managed directory is opened component-by-component from `/` with
//! `O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC`, created with `mkdirat` when missing
//! and re-opened after `EEXIST`. The root's parent directory is kept as an
//! anchor and the root binding (device + inode) is re-checked before each
//! operation; managed directories are resolved from that anchor and compared
//! with the identity recorded at initialization.
//!
//! All managed file I/O is relative to those directory descriptors: bounded
//! reads use `O_NOFOLLOW | O_NONBLOCK` plus `fstat` on the same descriptor,
//! atomic replace/new use `renameat`/`linkat` in the target directory, and
//! durability confirmation syncs the target and directory descriptors.
//! External import sources use a separate read-only capability.
//!
//! This module provides no absolute-path managed I/O fallback. On non-Unix
//! platforms initialization fails closed before any managed operation.

use std::ffi::OsString;
use std::io;
use std::path::{Component, Path};

pub(crate) const MANIFEST_FILE_NAME: &str = "draw-canvas-data.json";
pub(crate) const MAX_MANIFEST_BYTES: u64 = 4 * 1024;

pub(crate) struct DirectoryListing {
    pub(crate) names: Vec<String>,
    pub(crate) complete: bool,
}

/// Closed set of managed directories. Callers never supply a relative path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum ManagedDirectory {
    Root,
    Settings,
    Projects,
    History,
    Library,
    Images,
    Videos,
    Audios,
    Resources,
    Database,
    Cache,
    Tasks,
}

impl ManagedDirectory {
    pub(crate) const ALL: [Self; 11] = [
        Self::Settings,
        Self::Projects,
        Self::History,
        Self::Library,
        Self::Images,
        Self::Videos,
        Self::Audios,
        Self::Resources,
        Self::Database,
        Self::Cache,
        Self::Tasks,
    ];

    pub(crate) fn components(self) -> &'static [&'static str] {
        match self {
            Self::Root => &[],
            Self::Settings => &["settings"],
            Self::Projects => &["projects"],
            Self::History => &["history"],
            Self::Library => &["library"],
            Self::Images => &["library", "images"],
            Self::Videos => &["library", "videos"],
            Self::Audios => &["library", "audios"],
            Self::Resources => &["resources"],
            Self::Database => &["database"],
            Self::Cache => &["cache"],
            Self::Tasks => &["tasks"],
        }
    }
}

/// One managed target: a validated single-component name in a managed
/// directory. No separator, `..`, or empty name can reach a syscall.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ManagedFile {
    directory: ManagedDirectory,
    name: String,
}

impl ManagedFile {
    pub(crate) fn new(directory: ManagedDirectory, name: &str) -> io::Result<Self> {
        validate_component(name)?;
        Ok(Self {
            directory,
            name: name.to_string(),
        })
    }

    pub(crate) fn root(name: &str) -> io::Result<Self> {
        Self::new(ManagedDirectory::Root, name)
    }

    pub(crate) fn directory(&self) -> ManagedDirectory {
        self.directory
    }

    pub(crate) fn name(&self) -> &str {
        &self.name
    }
}

fn validate_component(name: &str) -> io::Result<()> {
    if name.is_empty()
        || name.len() > 255
        || name == "."
        || name == ".."
        || name.contains('/')
        || name.contains('\0')
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "受管文件名必须是单个有效组件",
        ));
    }
    Ok(())
}

/// Split an absolute path into checked single components. `..` is rejected;
/// `.` and the root prefix are ignored.
fn path_components(path: &Path) -> io::Result<Vec<OsString>> {
    if !path.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "受管路径必须是绝对路径",
        ));
    }
    let mut names = Vec::new();
    for component in path.components() {
        match component {
            Component::RootDir | Component::CurDir => {}
            Component::Normal(name) => names.push(name.to_os_string()),
            Component::ParentDir | Component::Prefix(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "受管路径不能包含 .. 或前缀",
                ));
            }
        }
    }
    Ok(names)
}

/// Crate-private test hooks. They exist only in test builds and are consumed
/// once; production code compiles this to an empty capability.
#[cfg(test)]
pub(crate) type MkdirHook = Box<dyn FnMut(&str) -> io::Result<()> + Send>;
#[cfg(test)]
pub(crate) type PublishHook = Box<dyn FnMut(&ManagedFile) + Send>;

#[cfg(test)]
#[derive(Default)]
pub(crate) struct TestHooks {
    pub(crate) before_mkdir: Option<MkdirHook>,
    pub(crate) before_publish: Option<PublishHook>,
    pub(crate) before_remove: Option<PublishHook>,
}

#[cfg(not(test))]
#[derive(Default)]
pub(crate) struct TestHooks;

#[cfg(unix)]
mod platform {
    use super::{
        MANIFEST_FILE_NAME, MAX_MANIFEST_BYTES, ManagedDirectory, ManagedFile, path_components,
        validate_component,
    };
    use crate::atomic::{AtomicWriteError, NewWriteError, WritePolicy};
    use crate::layout::{NativeLayout, validate_manifest_bytes};
    use rustix::fs::{
        AtFlags, Dir, FileType, Mode, OFlags, fchmod, fstat, fsync, linkat, mkdirat, open, openat,
        renameat, statat, unlinkat,
    };
    use rustix::io::Errno;
    use std::collections::BTreeMap;
    use std::ffi::OsString;
    use std::io::{self, Read, Write};
    use std::os::fd::OwnedFd;
    use std::path::Path;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU64, Ordering};

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    struct FileId {
        // u128 holds any platform dev_t/ino_t without a lossy or redundant
        // platform-specific cast.
        device: u128,
        inode: u128,
    }

    fn invalid_data(message: &str) -> io::Error {
        io::Error::new(io::ErrorKind::InvalidData, message)
    }

    fn invalid_input(message: &str) -> io::Error {
        io::Error::new(io::ErrorKind::InvalidInput, message)
    }

    fn open_error(error: Errno) -> io::Error {
        if error == Errno::LOOP {
            invalid_input("受管路径组件是符号链接")
        } else {
            error.into()
        }
    }

    fn directory_flags() -> OFlags {
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC | OFlags::NOFOLLOW
    }

    fn file_read_flags() -> OFlags {
        OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK
    }

    fn stat_id(stat: &rustix::fs::Stat) -> FileId {
        FileId {
            device: stat.st_dev as u128,
            inode: stat.st_ino as u128,
        }
    }

    fn fd_id(fd: &OwnedFd) -> io::Result<FileId> {
        let stat = fstat(fd).map_err(io::Error::from)?;
        Ok(stat_id(&stat))
    }

    fn reopen(anchor: &OwnedFd) -> io::Result<OwnedFd> {
        openat(anchor, ".", directory_flags(), Mode::empty()).map_err(open_error)
    }

    /// Walk checked single components from `anchor`; with `create`, missing
    /// directories are created and their parent entry is synced before the
    /// directory is opened again (EEXIST is re-opened, never treated as
    /// success).
    fn walk_directories(
        anchor: &OwnedFd,
        names: &[OsString],
        create: bool,
        hooks: Option<&Mutex<super::TestHooks>>,
    ) -> io::Result<OwnedFd> {
        let mut current = reopen(anchor)?;
        for name in names {
            match openat(&current, name.as_os_str(), directory_flags(), Mode::empty()) {
                Ok(child) => current = child,
                Err(Errno::NOENT) if create => {
                    if let Some(hooks) = hooks {
                        run_before_mkdir(hooks, &name.to_string_lossy())?;
                    }
                    // Another execution flow may win the mkdir race. EEXIST is
                    // not success by itself: re-open with NOFOLLOW and accept
                    // only a real directory.
                    match mkdirat(&current, name.as_os_str(), Mode::from(0o700)) {
                        Ok(()) => {}
                        Err(Errno::EXIST) => {}
                        Err(error) => return Err(io::Error::from(error)),
                    }
                    fsync(&current).map_err(io::Error::from)?;
                    current = openat(&current, name.as_os_str(), directory_flags(), Mode::empty())
                        .map_err(open_error)?;
                }
                Err(error) => return Err(open_error(error)),
            }
        }
        Ok(current)
    }

    fn read_regular_file(dirfd: &OwnedFd, name: &str, max_bytes: u64) -> io::Result<Vec<u8>> {
        let owned = openat(dirfd, name, file_read_flags(), Mode::empty()).map_err(open_error)?;
        let stat = fstat(&owned).map_err(io::Error::from)?;
        if !FileType::from_raw_mode(stat.st_mode).is_file() {
            return Err(invalid_data("受管路径不是普通文件"));
        }
        let size = u64::try_from(stat.st_size).map_err(|_| invalid_data("文件大小无效"))?;
        if size > max_bytes {
            return Err(invalid_data("文件超过读取上限"));
        }
        let mut file = std::fs::File::from(owned);
        let mut bytes = Vec::new();
        std::io::Read::by_ref(&mut file)
            .take(max_bytes.saturating_add(1))
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > max_bytes {
            return Err(invalid_data("文件超过读取上限"));
        }
        Ok(bytes)
    }

    fn create_temp(dirfd: &OwnedFd, counter: &AtomicU64) -> io::Result<(String, OwnedFd)> {
        for _ in 0..8 {
            let name = format!(
                ".tmp-{}-{}",
                std::process::id(),
                counter.fetch_add(1, Ordering::SeqCst)
            );
            match openat(
                dirfd,
                name.as_str(),
                OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::from(0o600),
            ) {
                Ok(fd) => {
                    fchmod(&fd, Mode::from(0o600)).map_err(io::Error::from)?;
                    return Ok((name, fd));
                }
                Err(Errno::EXIST) => continue,
                Err(error) => return Err(error.into()),
            }
        }
        Err(io::Error::other("无法创建临时文件"))
    }

    fn fill_temp(fd: OwnedFd, bytes: &[u8], policy: WritePolicy) -> io::Result<()> {
        let mut file = std::fs::File::from(fd);
        file.write_all(bytes)?;
        file.flush()?;
        if policy.fsync_file {
            file.sync_all()?;
        }
        Ok(())
    }

    fn unlink_temp(dirfd: &OwnedFd, name: &str) {
        let _ = unlinkat(dirfd, name, AtFlags::empty());
    }

    fn run_before_mkdir(hooks: &Mutex<super::TestHooks>, name: &str) -> io::Result<()> {
        #[cfg(test)]
        {
            let mut guard = hooks
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(hook) = guard.before_mkdir.as_mut() {
                hook(name)?;
            }
        }
        #[cfg(not(test))]
        {
            let _ = (hooks, name);
        }
        Ok(())
    }

    fn run_before_publish(hooks: &Mutex<super::TestHooks>, file: &ManagedFile) {
        #[cfg(test)]
        {
            let mut guard = hooks
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(hook) = guard.before_publish.as_mut() {
                hook(file);
            }
        }
        #[cfg(not(test))]
        {
            let _ = (hooks, file);
        }
    }

    fn run_before_remove(hooks: &Mutex<super::TestHooks>, file: &ManagedFile) {
        #[cfg(test)]
        {
            let mut hooks = hooks.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(hook) = hooks.before_remove.as_mut() {
                hook(file);
            }
        }
        #[cfg(not(test))]
        {
            let _ = (hooks, file);
        }
    }

    /// Reject a target that is already observable as a symlink or another
    /// non-regular type before replacing it. The final rename itself does not
    /// follow the last component; this check closes the "replace the link"
    /// gap for an already-present target without claiming to eliminate races
    /// around a concurrent last-component exchange.
    fn ensure_replaceable(directory: &OwnedFd, name: &str) -> io::Result<()> {
        match statat(directory, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) => {
                if FileType::from_raw_mode(stat.st_mode).is_file() {
                    Ok(())
                } else {
                    Err(invalid_input("受管目标不是普通文件，拒绝替换"))
                }
            }
            Err(Errno::NOENT) => Ok(()),
            Err(error) => Err(open_error(error)),
        }
    }

    /// One safely initialized managed root with retained anchors.
    pub(crate) struct ManagedRoot {
        parent: OwnedFd,
        root_name: OsString,
        root_id: FileId,
        directories: BTreeMap<ManagedDirectory, FileId>,
        temp_counter: AtomicU64,
        hooks: Mutex<super::TestHooks>,
    }

    impl ManagedRoot {
        /// Open or create the configured root exactly once and keep its
        /// parent anchor. Fails when an existing root/ancestor/managed
        /// directory is a symlink, when the root is the filesystem root, or on
        /// non-Unix platforms (the stub fails closed).
        pub(crate) fn open(layout: &NativeLayout) -> io::Result<Self> {
            #[cfg(test)]
            let hooks = super::TestHooks::default();
            #[cfg(not(test))]
            let hooks = super::TestHooks;
            Self::open_inner(layout, hooks)
        }

        #[cfg(test)]
        pub(crate) fn open_with_hooks(
            layout: &NativeLayout,
            hooks: super::TestHooks,
        ) -> io::Result<Self> {
            Self::open_inner(layout, hooks)
        }

        fn open_inner(layout: &NativeLayout, hooks: super::TestHooks) -> io::Result<Self> {
            let hooks = Mutex::new(hooks);
            let names = path_components(layout.root())?;
            let Some(root_name) = names.last().cloned() else {
                return Err(invalid_input("数据根不能是文件系统根"));
            };
            let parent_names = &names[..names.len() - 1];
            let filesystem_root =
                open("/", directory_flags(), Mode::empty()).map_err(open_error)?;
            let parent = walk_directories(&filesystem_root, parent_names, true, Some(&hooks))?;
            let root = match openat(
                &parent,
                root_name.as_os_str(),
                directory_flags(),
                Mode::empty(),
            ) {
                Ok(root) => root,
                Err(Errno::NOENT) => {
                    run_before_mkdir(&hooks, &root_name.to_string_lossy())?;
                    match mkdirat(&parent, root_name.as_os_str(), Mode::from(0o700)) {
                        Ok(()) => {}
                        Err(Errno::EXIST) => {}
                        Err(error) => return Err(io::Error::from(error)),
                    }
                    fsync(&parent).map_err(io::Error::from)?;
                    openat(
                        &parent,
                        root_name.as_os_str(),
                        directory_flags(),
                        Mode::empty(),
                    )
                    .map_err(open_error)?
                }
                Err(error) => return Err(open_error(error)),
            };
            let root_id = fd_id(&root)?;

            let mut directories = BTreeMap::new();
            for directory in ManagedDirectory::ALL {
                let names: Vec<OsString> =
                    directory.components().iter().map(OsString::from).collect();
                let child = walk_directories(&root, &names, true, Some(&hooks))?;
                directories.insert(directory, fd_id(&child)?);
            }

            let root = Self {
                parent,
                root_name,
                root_id,
                directories,
                temp_counter: AtomicU64::new(0),
                hooks,
            };
            root.ensure_manifest()?;
            Ok(root)
        }

        fn ensure_manifest(&self) -> io::Result<()> {
            let file = ManagedFile::root(MANIFEST_FILE_NAME)?;
            match self.read_file(&file, MAX_MANIFEST_BYTES) {
                Ok(bytes) => validate_manifest_bytes(&bytes),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    match self.write_new(
                        &file,
                        crate::layout::LAYOUT_MANIFEST_BYTES,
                        WritePolicy::DURABLE,
                    ) {
                        Ok(()) => Ok(()),
                        Err(NewWriteError::AlreadyExists) => {
                            let bytes = self.read_file(&file, MAX_MANIFEST_BYTES)?;
                            validate_manifest_bytes(&bytes)
                        }
                        Err(NewWriteError::BeforeReplace(error)) => Err(error),
                        Err(NewWriteError::AfterReplace(error)) => Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            format!("数据目录清单已写入但耐久性未确认: {error}"),
                        )),
                    }
                }
                Err(error) => Err(error),
            }
        }

        fn resolve_root(&self) -> io::Result<OwnedFd> {
            let root = openat(
                &self.parent,
                self.root_name.as_os_str(),
                directory_flags(),
                Mode::empty(),
            )
            .map_err(open_error)?;
            if fd_id(&root)? != self.root_id {
                return Err(invalid_input("受管数据根绑定已变化"));
            }
            Ok(root)
        }

        fn resolve_directory(&self, directory: ManagedDirectory) -> io::Result<OwnedFd> {
            let root = self.resolve_root()?;
            if directory == ManagedDirectory::Root {
                return Ok(root);
            }
            let names: Vec<OsString> = directory.components().iter().map(OsString::from).collect();
            let child = walk_directories(&root, &names, false, None)?;
            if Some(&fd_id(&child)?) != self.directories.get(&directory) {
                return Err(invalid_input("受管目录绑定已变化"));
            }
            Ok(child)
        }

        fn verify_directory(&self, directory: ManagedDirectory) -> io::Result<()> {
            self.resolve_directory(directory).map(|_| ())
        }

        pub(crate) fn read_file(&self, file: &ManagedFile, max_bytes: u64) -> io::Result<Vec<u8>> {
            let directory = self.resolve_directory(file.directory())?;
            read_regular_file(&directory, file.name(), max_bytes)
        }

        pub(crate) fn list_files(
            &self,
            directory: ManagedDirectory,
            max_entries: usize,
        ) -> io::Result<super::DirectoryListing> {
            let directory_fd = self.resolve_directory(directory)?;
            let entries = Dir::read_from(&directory_fd).map_err(io::Error::from)?;
            let mut names = Vec::new();
            let mut visited = 0;
            let mut complete = true;
            for entry in entries {
                let entry = entry.map_err(io::Error::from)?;
                let name = entry.file_name().to_bytes();
                if name == b"." || name == b".." {
                    continue;
                }
                if visited == max_entries {
                    complete = false;
                    break;
                }
                visited += 1;
                if let Ok(name) = std::str::from_utf8(name) {
                    names.push(name.to_owned());
                }
            }
            // Reject a changed root/directory binding before returning names.
            self.verify_directory(directory)?;
            names.sort();
            Ok(super::DirectoryListing { names, complete })
        }

        pub(crate) fn exists(&self, file: &ManagedFile) -> bool {
            let Ok(directory) = self.resolve_directory(file.directory()) else {
                return false;
            };
            match openat(&directory, file.name(), file_read_flags(), Mode::empty()) {
                Ok(owned) => fstat(&owned)
                    .map(|stat| FileType::from_raw_mode(stat.st_mode).is_file())
                    .unwrap_or(false),
                Err(_) => false,
            }
        }

        /// Single-writer project deletion. All reads/unlinks stay relative to
        /// the anchored Projects FD; links and changed bytes are rejected.
        /// As with replace, an external last-component exchange after the final
        /// check is outside the in-process single-writer guarantee.
        pub(crate) fn remove_document(
            &self,
            file: &ManagedFile,
            expected: Option<&[u8]>,
        ) -> Result<(), AtomicWriteError> {
            if file.directory() != ManagedDirectory::Projects
                || !file.name().ends_with(".drawcanvas")
            {
                return Err(invalid_input("只能删除受管画布文件").into());
            }
            let directory = self.resolve_directory(ManagedDirectory::Projects)?;
            run_before_remove(&self.hooks, file);
            self.verify_directory(ManagedDirectory::Projects)?;
            match expected {
                Some(expected) => {
                    let fd = openat(&directory, file.name(), file_read_flags(), Mode::empty())
                        .map_err(open_error)?;
                    let before = fstat(&fd).map_err(io::Error::from)?;
                    if !FileType::from_raw_mode(before.st_mode).is_file() {
                        return Err(invalid_input("项目目标不是普通文件").into());
                    }
                    let bytes = read_regular_file(&directory, file.name(), expected.len() as u64)?;
                    let after = statat(&directory, file.name(), AtFlags::SYMLINK_NOFOLLOW)
                        .map_err(io::Error::from)?;
                    if bytes != expected
                        || stat_id(&before) != stat_id(&after)
                        || before.st_size != after.st_size
                        || before.st_mtime != after.st_mtime
                        || before.st_mtime_nsec != after.st_mtime_nsec
                    {
                        return Err(invalid_input("项目文件已变化，请重新确认").into());
                    }
                    self.verify_directory(ManagedDirectory::Projects)?;
                    unlinkat(&directory, file.name(), AtFlags::empty()).map_err(io::Error::from)?;
                }
                None => match statat(&directory, file.name(), AtFlags::SYMLINK_NOFOLLOW) {
                    Err(Errno::NOENT) => {}
                    Err(error) => return Err(AtomicWriteError::BeforeReplace(error.into())),
                    Ok(_) => return Err(invalid_input("项目文件已重新出现，请重新确认").into()),
                },
            }
            fsync(&directory)
                .map_err(io::Error::from)
                .and_then(|()| self.verify_directory(ManagedDirectory::Projects))
                .map_err(AtomicWriteError::AfterReplace)
        }

        /// Write only the explicitly selected external document. Every parent
        /// is opened without following links; managed data is excluded by
        /// directory identity, including case aliases on macOS.
        pub(crate) fn export_document(
            &self,
            path: &Path,
            bytes: &[u8],
        ) -> Result<(), AtomicWriteError> {
            let names = path_components(path)?;
            let name = names
                .last()
                .and_then(|name| name.to_str())
                .ok_or_else(|| invalid_input("导出文件名无效"))?;
            validate_component(name)?;
            let parents = &names[..names.len() - 1];
            let resolve = || -> io::Result<OwnedFd> {
                self.verify_directory(ManagedDirectory::Root)?;
                let mut directory =
                    open("/", directory_flags(), Mode::empty()).map_err(open_error)?;
                for component in parents {
                    directory = openat(
                        &directory,
                        component.as_os_str(),
                        directory_flags(),
                        Mode::empty(),
                    )
                    .map_err(open_error)?;
                    let identity = fd_id(&directory)?;
                    if identity == self.root_id
                        || self.directories.values().any(|id| *id == identity)
                    {
                        return Err(invalid_input("请选择数据目录之外的导出位置"));
                    }
                }
                Ok(directory)
            };
            let directory = resolve()?;
            let identity = fd_id(&directory)?;
            let verify = || -> io::Result<()> {
                if fd_id(&resolve()?)? != identity {
                    return Err(invalid_input("导出目录绑定已变化"));
                }
                Ok(())
            };
            let (temp_name, temp_fd) = create_temp(&directory, &self.temp_counter)?;
            let preparation = fill_temp(temp_fd, bytes, WritePolicy::DURABLE)
                .and_then(|()| verify())
                .and_then(|()| ensure_replaceable(&directory, name));
            if let Err(error) = preparation {
                unlink_temp(&directory, &temp_name);
                return Err(AtomicWriteError::BeforeReplace(error));
            }
            if let Err(error) = renameat(&directory, temp_name.as_str(), &directory, name) {
                unlink_temp(&directory, &temp_name);
                return Err(AtomicWriteError::BeforeReplace(error.into()));
            }
            fsync(&directory)
                .map_err(io::Error::from)
                .and_then(|()| verify())
                .map_err(AtomicWriteError::AfterReplace)
        }

        pub(crate) fn write_atomic(
            &self,
            file: &ManagedFile,
            bytes: &[u8],
            policy: WritePolicy,
        ) -> Result<(), AtomicWriteError> {
            let directory = self
                .resolve_directory(file.directory())
                .map_err(AtomicWriteError::BeforeReplace)?;
            let (temp_name, temp_fd) = create_temp(&directory, &self.temp_counter)
                .map_err(AtomicWriteError::BeforeReplace)?;
            if let Err(error) = fill_temp(temp_fd, bytes, policy) {
                unlink_temp(&directory, &temp_name);
                return Err(AtomicWriteError::BeforeReplace(error));
            }
            run_before_publish(&self.hooks, file);
            if let Err(error) = ensure_replaceable(&directory, file.name()) {
                unlink_temp(&directory, &temp_name);
                return Err(AtomicWriteError::BeforeReplace(error));
            }
            if let Err(error) = renameat(&directory, temp_name.as_str(), &directory, file.name()) {
                unlink_temp(&directory, &temp_name);
                return Err(AtomicWriteError::BeforeReplace(error.into()));
            }
            if policy.fsync_directory
                && let Err(error) = fsync(&directory)
            {
                return Err(AtomicWriteError::AfterReplace(error.into()));
            }
            if let Err(error) = self.verify_directory(file.directory()) {
                return Err(AtomicWriteError::AfterReplace(error));
            }
            Ok(())
        }

        pub(crate) fn write_new(
            &self,
            file: &ManagedFile,
            bytes: &[u8],
            policy: WritePolicy,
        ) -> Result<(), NewWriteError> {
            let directory = self
                .resolve_directory(file.directory())
                .map_err(NewWriteError::BeforeReplace)?;
            let (temp_name, temp_fd) = create_temp(&directory, &self.temp_counter)
                .map_err(NewWriteError::BeforeReplace)?;
            if let Err(error) = fill_temp(temp_fd, bytes, policy) {
                unlink_temp(&directory, &temp_name);
                return Err(NewWriteError::BeforeReplace(error));
            }
            run_before_publish(&self.hooks, file);
            match linkat(
                &directory,
                temp_name.as_str(),
                &directory,
                file.name(),
                AtFlags::empty(),
            ) {
                Ok(()) => {
                    unlink_temp(&directory, &temp_name);
                    if policy.fsync_directory
                        && let Err(error) = fsync(&directory)
                    {
                        return Err(NewWriteError::AfterReplace(error.into()));
                    }
                    if let Err(error) = self.verify_directory(file.directory()) {
                        return Err(NewWriteError::AfterReplace(error));
                    }
                    Ok(())
                }
                Err(Errno::EXIST) => {
                    unlink_temp(&directory, &temp_name);
                    Err(NewWriteError::AlreadyExists)
                }
                Err(error) => {
                    unlink_temp(&directory, &temp_name);
                    Err(NewWriteError::BeforeReplace(error.into()))
                }
            }
        }

        pub(crate) fn confirm_durable(&self, file: &ManagedFile) -> io::Result<()> {
            let directory = self.resolve_directory(file.directory())?;
            let owned = openat(&directory, file.name(), file_read_flags(), Mode::empty())
                .map_err(open_error)?;
            let stat = fstat(&owned).map_err(io::Error::from)?;
            if !FileType::from_raw_mode(stat.st_mode).is_file() {
                return Err(invalid_data("受管路径不是普通文件"));
            }
            fsync(&owned).map_err(io::Error::from)?;
            fsync(&directory).map_err(io::Error::from)?;
            self.verify_directory(file.directory())
        }
    }

    /// Read-only capability for an external import source (directory or single
    /// image). It can only read; it never creates, replaces, or removes.
    pub(crate) struct ImportSource {
        directory: OwnedFd,
    }

    impl ImportSource {
        /// Open an existing directory as a read-only source anchor.
        pub(crate) fn open(path: &Path) -> io::Result<Self> {
            let absolute = if path.is_absolute() {
                path.to_path_buf()
            } else {
                std::env::current_dir()?.join(path)
            };
            let names = path_components(&absolute)?;
            if names.is_empty() {
                return Err(invalid_input("导入源不能是文件系统根"));
            }
            let filesystem_root =
                open("/", directory_flags(), Mode::empty()).map_err(open_error)?;
            let directory = walk_directories(&filesystem_root, &names, false, None)?;
            Ok(Self { directory })
        }

        pub(crate) fn read_file(&self, name: &str, max_bytes: u64) -> io::Result<Vec<u8>> {
            validate_component(name)?;
            read_regular_file(&self.directory, name, max_bytes)
        }

        /// Read a package media file at `library/<kind>/<name>`, opening each
        /// component with NOFOLLOW from the already anchored source root.
        pub(crate) fn read_media(
            &self,
            directory: ManagedDirectory,
            name: &str,
            max_bytes: u64,
        ) -> io::Result<Vec<u8>> {
            validate_component(name)?;
            let components = directory.components();
            let names: Vec<OsString> = components.iter().map(OsString::from).collect();
            let media_directory = walk_directories(&self.directory, &names, false, None)?;
            read_regular_file(&media_directory, name, max_bytes)
        }

        /// Read one explicitly selected file from its parent directory anchor.
        pub(crate) fn read_explicit_file(path: &Path, max_bytes: u64) -> io::Result<Vec<u8>> {
            let absolute = if path.is_absolute() {
                path.to_path_buf()
            } else {
                std::env::current_dir()?.join(path)
            };
            let names = path_components(&absolute)?;
            let Some(file_name) = names.last() else {
                return Err(invalid_input("导入源不能是文件系统根"));
            };
            let parent_path = absolute
                .parent()
                .ok_or_else(|| invalid_input("导入源不能是文件系统根"))?;
            let parent = Self::open(parent_path)?;
            read_regular_file(&parent.directory, &file_name.to_string_lossy(), max_bytes)
        }
    }
}

#[cfg(not(unix))]
mod platform {
    use super::{ManagedDirectory, ManagedFile};
    use crate::atomic::{AtomicWriteError, NewWriteError, WritePolicy};
    use crate::layout::NativeLayout;
    use std::io;
    use std::path::Path;

    fn unsupported() -> io::Error {
        io::Error::new(
            io::ErrorKind::Unsupported,
            "受管存储后端仅支持 Unix；当前平台 fail-closed",
        )
    }

    pub(crate) struct ManagedRoot;

    impl ManagedRoot {
        pub(crate) fn open(_layout: &NativeLayout) -> io::Result<Self> {
            Err(unsupported())
        }

        pub(crate) fn remove_document(
            &self,
            _file: &ManagedFile,
            _expected: Option<&[u8]>,
        ) -> Result<(), AtomicWriteError> {
            Err(AtomicWriteError::BeforeReplace(unsupported()))
        }

        pub(crate) fn export_document(
            &self,
            _path: &Path,
            _bytes: &[u8],
        ) -> Result<(), AtomicWriteError> {
            Err(AtomicWriteError::BeforeReplace(unsupported()))
        }

        pub(crate) fn list_files(
            &self,
            _directory: super::ManagedDirectory,
            _max_entries: usize,
        ) -> io::Result<super::DirectoryListing> {
            Err(unsupported())
        }

        pub(crate) fn read_file(
            &self,
            _file: &ManagedFile,
            _max_bytes: u64,
        ) -> io::Result<Vec<u8>> {
            Err(unsupported())
        }

        pub(crate) fn exists(&self, _file: &ManagedFile) -> bool {
            false
        }

        pub(crate) fn write_atomic(
            &self,
            _file: &ManagedFile,
            _bytes: &[u8],
            _policy: WritePolicy,
        ) -> Result<(), AtomicWriteError> {
            Err(AtomicWriteError::BeforeReplace(unsupported()))
        }

        pub(crate) fn write_new(
            &self,
            _file: &ManagedFile,
            _bytes: &[u8],
            _policy: WritePolicy,
        ) -> Result<(), NewWriteError> {
            Err(NewWriteError::BeforeReplace(unsupported()))
        }

        pub(crate) fn confirm_durable(&self, _file: &ManagedFile) -> io::Result<()> {
            Err(unsupported())
        }
    }

    pub(crate) struct ImportSource;

    impl ImportSource {
        pub(crate) fn open(_path: &Path) -> io::Result<Self> {
            Err(unsupported())
        }

        pub(crate) fn read_file(&self, _name: &str, _max_bytes: u64) -> io::Result<Vec<u8>> {
            Err(unsupported())
        }

        pub(crate) fn read_media(
            &self,
            _directory: ManagedDirectory,
            _name: &str,
            _max_bytes: u64,
        ) -> io::Result<Vec<u8>> {
            Err(unsupported())
        }

        pub(crate) fn read_explicit_file(_path: &Path, _max_bytes: u64) -> io::Result<Vec<u8>> {
            Err(unsupported())
        }
    }
}

pub(crate) use platform::{ImportSource, ManagedRoot};
