//! Native data root resolution and stage-2 isolation guard.
//!
//! Contract source: `docs/migration/core-contracts.md` §3 (plan D9/D13).
//!
//! This module deliberately does **not** read, create, or update the legacy
//! Electron locator or data directory. Stage 2 only proves that the native root
//! can be isolated, laid out, and rejected when it overlaps the legacy root.

use crate::error::{DesktopError, DesktopResult, ErrorCode};
use std::ffi::OsString;
use std::fs;
use std::path::{Component, Path, PathBuf};

pub const LAYOUT_MANIFEST_FILE_NAME: &str = "draw-canvas-data.json";
pub const LAYOUT_VERSION: u32 = 1;
/// Manifest `application` identity written by the Electron implementation
/// (`app-data-layout.ts:25-33`).
pub const LAYOUT_APPLICATION: &str = "draw-canvas";
/// Exact manifest bytes used by the Electron implementation
/// (`app-data-layout.ts:25-33`).
pub const LAYOUT_MANIFEST_BYTES: &[u8] =
    b"{\n  \"schemaVersion\": 1,\n  \"application\": \"draw-canvas\"\n}\n";
pub const TASK_TABLE_RELATIVE_PATH: &str = "tasks/generation-tasks.json";
/// Optional explicit declaration of a known legacy data root. This is a
/// caller-supplied path, never a discovered locator.
pub const LEGACY_DATA_DIR_ENV: &str = "DRAW_CANVAS_LEGACY_DATA_DIR";
const MAX_EXISTING_MANIFEST_BYTES: u64 = 4 * 1024;
const MAX_MANIFEST_JSON_DEPTH: usize = 8;

/// An absolute, isolated native data root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeLayout {
    root: PathBuf,
    known_legacy_root: Option<PathBuf>,
}

impl NativeLayout {
    /// Build a layout from an absolute path. Relative paths, empty paths, and
    /// paths containing `..` are rejected so a caller cannot escape the root it
    /// resolved.
    pub fn new(root: impl Into<PathBuf>) -> DesktopResult<Self> {
        let root = root.into();
        if root.as_os_str().is_empty() {
            return Err(DesktopError::new(
                ErrorCode::InvalidInput,
                None,
                "数据目录不能为空",
            ));
        }
        if !root.is_absolute() {
            return Err(DesktopError::new(
                ErrorCode::InvalidInput,
                None,
                "数据目录必须是绝对路径",
            ));
        }
        if root.components().any(|c| matches!(c, Component::ParentDir)) {
            return Err(DesktopError::new(
                ErrorCode::InvalidInput,
                None,
                "数据目录不能包含 ..",
            ));
        }
        Ok(Self {
            root,
            known_legacy_root: None,
        })
    }

    /// Stage-2 entry: `DRAW_CANVAS_NATIVE_DATA_DIR` must be explicitly set.
    /// Relative values are resolved against `cwd` (the repo root for the spike).
    pub fn from_env_value(env_value: Option<OsString>, cwd: &Path) -> DesktopResult<Self> {
        let value = env_value.filter(|value| !value.is_empty()).ok_or_else(|| {
            DesktopError::new(
                ErrorCode::InvalidInput,
                None,
                "第 2 阶段必须显式设置 DRAW_CANVAS_NATIVE_DATA_DIR",
            )
        })?;
        let path = PathBuf::from(value);
        let absolute = if path.is_absolute() {
            path
        } else {
            cwd.join(path)
        };
        Self::new(absolute)
    }

    /// Read the process environment and current directory.
    ///
    /// An optional `DRAW_CANVAS_LEGACY_DATA_DIR` declares a known legacy data
    /// root. It is a caller-supplied absolute path, never discovered from a
    /// locator file; overlapping roots are rejected before any creation.
    pub fn from_environment() -> DesktopResult<Self> {
        let cwd = std::env::current_dir().map_err(|error| {
            DesktopError::new(
                ErrorCode::IoError,
                None,
                format!("无法读取当前目录: {error}"),
            )
        })?;
        Self::from_env_values(
            std::env::var_os(crate::NATIVE_DATA_DIR_ENV),
            std::env::var_os(LEGACY_DATA_DIR_ENV),
            &cwd,
        )
    }

    fn from_env_values(
        native: Option<OsString>,
        legacy: Option<OsString>,
        cwd: &Path,
    ) -> DesktopResult<Self> {
        let layout = Self::from_env_value(native, cwd)?;
        match legacy.filter(|value| !value.is_empty()) {
            None => Ok(layout),
            Some(value) => {
                let legacy = PathBuf::from(value);
                if !legacy.is_absolute() {
                    return Err(DesktopError::new(
                        ErrorCode::InvalidInput,
                        None,
                        format!("{LEGACY_DATA_DIR_ENV} 必须是绝对路径"),
                    ));
                }
                Ok(layout.with_known_legacy_root(legacy))
            }
        }
    }

    /// Explicitly attach a known legacy root for overlap rejection.
    pub fn with_known_legacy_root(mut self, legacy_root: impl Into<PathBuf>) -> Self {
        self.known_legacy_root = Some(legacy_root.into());
        self
    }

    pub fn known_legacy_root(&self) -> Option<&Path> {
        self.known_legacy_root.as_deref()
    }

    /// Reject overlap with the declared known legacy root. Called before any
    /// mkdir/manifest write by both `ensure` and `CoreApp::new`.
    pub fn reject_known_legacy_overlap(&self) -> DesktopResult<()> {
        match &self.known_legacy_root {
            Some(legacy) => reject_legacy_overlap(&self.root, legacy),
            None => Ok(()),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn manifest_path(&self) -> PathBuf {
        self.root.join(LAYOUT_MANIFEST_FILE_NAME)
    }

    pub fn tasks_directory(&self) -> PathBuf {
        self.root.join("tasks")
    }

    pub fn task_table_path(&self) -> PathBuf {
        self.root.join(TASK_TABLE_RELATIVE_PATH)
    }

    /// Initialize the managed root through the directory-handle backend.
    ///
    /// `CoreApp` keeps the capability returned by `ManagedRoot::open`; this
    /// public entry is for callers that only need the layout to exist. There is
    /// no path-based fallback: Unix opens/creates every component relative to
    /// retained directory descriptors, other platforms fail closed.
    pub fn ensure(&self) -> DesktopResult<()> {
        self.reject_known_legacy_overlap()?;
        crate::managed::ManagedRoot::open(self)
            .map(|_| ())
            .map_err(|error| {
                DesktopError::new(
                    ErrorCode::IoError,
                    None,
                    format!("初始化数据目录失败: {error}"),
                )
            })
    }
}

/// B9: bounded, strict validation of manifest bytes.
///
/// Rejects invalid UTF-8, duplicate keys, unknown `schemaVersion`/`application`.
/// Reads/writes are anchored in `managed`; this function only validates bytes
/// and never touches the filesystem.
pub(crate) fn validate_manifest_bytes(bytes: &[u8]) -> std::io::Result<()> {
    let invalid = |message: String| std::io::Error::new(std::io::ErrorKind::InvalidData, message);
    let value = crate::json::parse_bounded(
        bytes,
        MAX_EXISTING_MANIFEST_BYTES as usize,
        MAX_MANIFEST_JSON_DEPTH,
    )
    .map_err(|error| invalid(format!("数据目录清单无法解析: {}", error.message())))?;
    let object = value
        .as_object()
        .ok_or_else(|| invalid("数据目录清单必须是 JSON 对象".to_string()))?;
    if object.get("schemaVersion").and_then(|value| value.as_u64())
        != Some(u64::from(LAYOUT_VERSION))
    {
        return Err(invalid("数据目录清单 schemaVersion 不受支持".to_string()));
    }
    if object.get("application").and_then(|value| value.as_str()) != Some(LAYOUT_APPLICATION) {
        return Err(invalid("数据目录清单 application 不匹配".to_string()));
    }
    Ok(())
}

/// Reject a native root that equals or is nested with the legacy Electron root.
///
/// Both sides are canonicalized leniently (existing ancestors are resolved, so a
/// symlinked alias of the same directory is caught). Pure lexical normalization
/// would miss that case.
pub fn reject_legacy_overlap(native_root: &Path, legacy_root: &Path) -> DesktopResult<()> {
    let native = canonicalize_lenient(native_root);
    let legacy = canonicalize_lenient(legacy_root);
    if native == legacy || native.starts_with(&legacy) || legacy.starts_with(&native) {
        return Err(DesktopError::new(
            ErrorCode::StorageConflict,
            None,
            "原生数据目录不能与旧 Electron 数据目录相同或互相包含",
        ));
    }
    Ok(())
}

/// Default prototype root on macOS (plan D13).
pub fn macos_default_root(home: &Path) -> PathBuf {
    home.join("Library")
        .join("Application Support")
        .join(crate::APP_DISPLAY_NAME)
}

/// Default prototype root on Windows (plan D13).
pub fn windows_default_root(local_app_data: &Path) -> PathBuf {
    local_app_data.join(crate::APP_DISPLAY_NAME)
}

/// Default prototype root on Linux (plan D13). Only an absolute
/// `XDG_DATA_HOME` is accepted; otherwise fall back to `~/.local/share`.
pub fn linux_default_root(home: &Path, xdg_data_home: Option<&Path>) -> PathBuf {
    let base = xdg_data_home
        .filter(|path| path.is_absolute())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| home.join(".local").join("share"));
    base.join("drawcanvas-native-preview")
}

/// Platform default root for the preview identity.
pub fn default_native_root() -> DesktopResult<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let home = home_directory()?;
        Ok(macos_default_root(&home))
    }
    #[cfg(target_os = "windows")]
    {
        let local_app_data = std::env::var_os("LOCALAPPDATA")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .ok_or_else(|| {
                DesktopError::new(ErrorCode::IoError, None, "无法确定 LOCALAPPDATA 目录")
            })?;
        if !local_app_data.is_absolute() {
            return Err(DesktopError::new(
                ErrorCode::InvalidInput,
                None,
                "LOCALAPPDATA 不是绝对路径",
            ));
        }
        Ok(windows_default_root(&local_app_data))
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let home = home_directory()?;
        let xdg = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from);
        Ok(linux_default_root(&home, xdg.as_deref()))
    }
}

fn home_directory() -> DesktopResult<PathBuf> {
    std::env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .ok_or_else(|| DesktopError::new(ErrorCode::IoError, None, "无法确定用户主目录"))
}

/// Canonicalize the longest existing ancestor, then append the remaining
/// components lexically. Missing paths therefore still compare consistently.
fn canonicalize_lenient(path: &Path) -> PathBuf {
    if let Ok(canonical) = fs::canonicalize(path) {
        return canonical;
    }
    let mut current = path.to_path_buf();
    let mut missing: Vec<OsString> = Vec::new();
    while let Some(parent) = current.parent() {
        let Some(name) = current.file_name() else {
            break;
        };
        missing.push(name.to_os_string());
        if let Ok(canonical) = fs::canonicalize(parent) {
            let mut result = canonical;
            for component in missing.iter().rev() {
                result.push(component);
            }
            return result;
        }
        current = parent.to_path_buf();
    }
    path.to_path_buf()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unique_test_dir(name: &str) -> PathBuf {
        // Resolve the raw temporary alias (/var on macOS) so tests exercise a
        // real private absolute root, matching the production requirement.
        let temp = std::fs::canonicalize(std::env::temp_dir()).unwrap();
        let base = temp.join(format!(
            "drawcanvas-core-layout-{}-{}",
            std::process::id(),
            name
        ));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).expect("create test dir");
        base
    }

    #[test]
    fn ensure_creates_layout_and_manifest_once() {
        let dir = unique_test_dir("ensure");
        let layout = NativeLayout::new(dir.join("native")).unwrap();
        layout.ensure().unwrap();
        layout.ensure().unwrap();

        assert!(layout.root().join("settings").is_dir());
        assert!(layout.root().join("library/images").is_dir());
        assert!(layout.root().join("library/videos").is_dir());
        assert!(layout.root().join("library/audios").is_dir());
        assert!(layout.root().join("tasks").is_dir());
        assert_eq!(
            fs::read(layout.manifest_path()).unwrap(),
            LAYOUT_MANIFEST_BYTES
        );
        assert_eq!(
            layout.task_table_path(),
            layout.root().join("tasks").join("generation-tasks.json")
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(layout.root()).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o700);
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn stage2_requires_explicit_env() {
        let dir = unique_test_dir("env");
        let error = NativeLayout::from_env_value(None, &dir).unwrap_err();
        assert_eq!(error.code(), ErrorCode::InvalidInput);
        assert!(error.message().contains("DRAW_CANVAS_NATIVE_DATA_DIR"));

        let layout =
            NativeLayout::from_env_value(Some(OsString::from(".local-data/native-preview")), &dir)
                .unwrap();
        assert_eq!(layout.root(), dir.join(".local-data/native-preview"));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn rejects_relative_parent_escape() {
        let dir = unique_test_dir("escape");
        let error =
            NativeLayout::from_env_value(Some(OsString::from("../escape")), &dir).unwrap_err();
        assert_eq!(error.code(), ErrorCode::InvalidInput);

        let error = NativeLayout::new("relative/path").unwrap_err();
        assert_eq!(error.code(), ErrorCode::InvalidInput);
        assert_eq!(
            NativeLayout::new(dir.join("a/../b")).unwrap_err().code(),
            ErrorCode::InvalidInput
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn rejects_same_nested_and_symlinked_legacy_roots() {
        let dir = unique_test_dir("overlap");
        let legacy = dir.join("Legacy");
        fs::create_dir_all(&legacy).unwrap();
        let native = dir.join("Native");
        fs::create_dir_all(&native).unwrap();

        assert!(reject_legacy_overlap(&native, &legacy).is_ok());
        assert_eq!(
            reject_legacy_overlap(&legacy, &legacy).unwrap_err().code(),
            ErrorCode::StorageConflict
        );
        assert_eq!(
            reject_legacy_overlap(&legacy.join("nested"), &legacy)
                .unwrap_err()
                .code(),
            ErrorCode::StorageConflict
        );
        assert_eq!(
            reject_legacy_overlap(&legacy, &legacy.join("nested"))
                .unwrap_err()
                .code(),
            ErrorCode::StorageConflict
        );

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&legacy, dir.join("LegacyAlias")).unwrap();
            assert_eq!(
                reject_legacy_overlap(&dir.join("LegacyAlias"), &legacy)
                    .unwrap_err()
                    .code(),
                ErrorCode::StorageConflict
            );
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn default_roots_match_the_frozen_contract() {
        let home = Path::new("/home/fixture");
        assert_eq!(
            macos_default_root(home),
            PathBuf::from("/home/fixture/Library/Application Support/DrawCanvas Native Preview")
        );
        // Path separators are platform-specific; this assertion verifies the
        // join shape on the host, not Windows drive semantics (stage 2 has no
        // Windows environment to run it on).
        assert_eq!(
            windows_default_root(Path::new("/local-app-data")),
            PathBuf::from("/local-app-data/DrawCanvas Native Preview")
        );
        assert_eq!(
            linux_default_root(home, Some(Path::new("/data/xdg"))),
            PathBuf::from("/data/xdg/drawcanvas-native-preview")
        );
        assert_eq!(
            linux_default_root(home, Some(Path::new("relative/xdg"))),
            PathBuf::from("/home/fixture/.local/share/drawcanvas-native-preview")
        );
    }

    #[test]
    fn ensure_failure_is_reported_without_panicking() {
        let dir = unique_test_dir("manifest-dir");
        let layout = NativeLayout::new(dir.join("native")).unwrap();
        fs::create_dir_all(layout.manifest_path()).unwrap();
        let error = layout.ensure().unwrap_err();
        assert_eq!(error.code(), ErrorCode::IoError);
        assert!(fs::metadata(layout.manifest_path()).unwrap().is_dir());
        fs::remove_dir_all(&dir).unwrap();
    }
    #[test]
    fn rejects_existing_manifest_with_unknown_identity_without_rewriting_it() {
        let cases: [&[u8]; 4] = [
            b"{\"schemaVersion\":999,\"application\":\"draw-canvas\"}",
            b"{\"schemaVersion\":1,\"application\":\"wrong\"}",
            b"{\"schemaVersion\":1,\"schemaVersion\":1,\"application\":\"draw-canvas\"}",
            b"{\"schemaVersion\":1,\"application\":\"draw-canvas\xff\"}",
        ];
        for (index, bytes) in cases.iter().enumerate() {
            let dir = unique_test_dir(&format!("manifest-bad-{index}"));
            let layout = NativeLayout::new(dir.join("native")).unwrap();
            fs::create_dir_all(layout.root()).unwrap();
            fs::write(layout.manifest_path(), bytes).unwrap();
            let error = layout.ensure().unwrap_err();
            assert_eq!(error.code(), ErrorCode::IoError, "case {index}");
            assert_eq!(
                fs::read(layout.manifest_path()).unwrap(),
                *bytes,
                "case {index} must not rewrite the manifest"
            );
            fs::remove_dir_all(&dir).unwrap();
        }
    }

    #[test]
    fn accepts_existing_valid_manifest_without_reformatting_it() {
        let dir = unique_test_dir("manifest-preserved");
        let layout = NativeLayout::new(dir.join("native")).unwrap();
        fs::create_dir_all(layout.root()).unwrap();
        let custom = b"{\"schemaVersion\":1,\"application\":\"draw-canvas\"}";
        fs::write(layout.manifest_path(), custom).unwrap();
        layout.ensure().unwrap();
        assert_eq!(fs::read(layout.manifest_path()).unwrap(), custom);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn first_creation_writes_the_expected_manifest() {
        let dir = unique_test_dir("manifest-first");
        let layout = NativeLayout::new(dir.join("native")).unwrap();
        layout.ensure().unwrap();
        assert_eq!(
            fs::read(layout.manifest_path()).unwrap(),
            LAYOUT_MANIFEST_BYTES
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlinked_manifest_without_touching_the_target() {
        use std::os::unix::fs::symlink;
        let dir = unique_test_dir("manifest-symlink");
        let layout = NativeLayout::new(dir.join("native")).unwrap();
        fs::create_dir_all(layout.root()).unwrap();
        let target = dir.join("outside-manifest.json");
        fs::write(&target, LAYOUT_MANIFEST_BYTES).unwrap();
        symlink(&target, layout.manifest_path()).unwrap();
        let error = layout.ensure().unwrap_err();
        assert_eq!(error.code(), ErrorCode::IoError);
        assert_eq!(fs::read(&target).unwrap(), LAYOUT_MANIFEST_BYTES);
        fs::remove_dir_all(&dir).unwrap();
    }
    #[test]
    fn known_legacy_root_overlap_is_rejected_before_creation() {
        let dir = unique_test_dir("legacy-overlap");
        let equal = dir.join("same");
        let layout = NativeLayout::new(equal.clone())
            .unwrap()
            .with_known_legacy_root(equal.clone());
        let error = layout.ensure().unwrap_err();
        assert_eq!(error.code(), ErrorCode::StorageConflict);
        assert!(!equal.exists());

        let parent = dir.join("parent");
        let child = parent.join("child");
        let nested = NativeLayout::new(child.clone())
            .unwrap()
            .with_known_legacy_root(parent.clone());
        assert_eq!(
            nested.ensure().unwrap_err().code(),
            ErrorCode::StorageConflict
        );
        assert!(!parent.exists() && !child.exists());

        let contains = NativeLayout::new(parent.clone())
            .unwrap()
            .with_known_legacy_root(child.clone());
        assert_eq!(
            contains.ensure().unwrap_err().code(),
            ErrorCode::StorageConflict
        );
        assert!(!parent.exists() && !child.exists());

        fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn known_legacy_root_alias_is_rejected_without_writing() {
        use std::os::unix::fs::symlink;
        let dir = unique_test_dir("legacy-alias");
        let legacy = dir.join("legacy");
        fs::create_dir_all(&legacy).unwrap();
        let sentinel = legacy.join("sentinel.txt");
        fs::write(&sentinel, b"legacy").unwrap();
        let alias = dir.join("legacy-alias");
        symlink(&legacy, &alias).unwrap();
        let layout = NativeLayout::new(legacy.clone())
            .unwrap()
            .with_known_legacy_root(alias);
        let error = layout.ensure().unwrap_err();
        assert_eq!(error.code(), ErrorCode::StorageConflict);
        assert_eq!(fs::read(&sentinel).unwrap(), b"legacy");
        assert!(!legacy.join(LAYOUT_MANIFEST_FILE_NAME).exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn non_overlapping_known_legacy_root_allows_initialization() {
        let dir = unique_test_dir("legacy-separate");
        let legacy = dir.join("legacy");
        fs::create_dir_all(&legacy).unwrap();
        let native = dir.join("native");
        NativeLayout::new(native.clone())
            .unwrap()
            .with_known_legacy_root(legacy)
            .ensure()
            .unwrap();
        assert!(native.join(LAYOUT_MANIFEST_FILE_NAME).is_file());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn from_env_values_reads_optional_legacy_declaration() {
        let dir = unique_test_dir("legacy-env");
        let native = dir.join("native");
        let overlapping = NativeLayout::from_env_values(
            Some(native.clone().into_os_string()),
            Some(dir.clone().into_os_string()),
            &dir,
        )
        .unwrap();
        assert_eq!(
            overlapping.ensure().unwrap_err().code(),
            ErrorCode::StorageConflict
        );
        assert!(!native.exists());
        assert!(!dir.join(LAYOUT_MANIFEST_FILE_NAME).exists());

        let relative = NativeLayout::from_env_values(
            Some(native.clone().into_os_string()),
            Some("relative/legacy".into()),
            &dir,
        )
        .unwrap_err();
        assert_eq!(relative.code(), ErrorCode::InvalidInput);

        let legacy = dir.join("legacy");
        fs::create_dir_all(&legacy).unwrap();
        let relative_native = dir.join("native-ok");
        let layout = NativeLayout::from_env_values(
            Some(relative_native.into_os_string()),
            Some(legacy.into_os_string()),
            &dir,
        )
        .unwrap();
        assert!(layout.known_legacy_root().is_some());
        layout.ensure().unwrap();
        fs::remove_dir_all(&dir).unwrap();
    }
}
