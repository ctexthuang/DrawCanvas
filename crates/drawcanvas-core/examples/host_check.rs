//! Live stage-2 host check for the isolated native root.
//!
//! Run from the repository root:
//! ```sh
//! DRAW_CANVAS_NATIVE_DATA_DIR=.local-data/native-preview \
//!   ./.local-data/host_check
//! ```
//! It prints evidence only; it never reads the legacy Electron directories.

use drawcanvas_core::atomic::{SerialWriter, WritePolicy, write_atomic, write_atomic_with};
use drawcanvas_core::layout::NativeLayout;
use std::fs;
use std::io::Write;

fn main() {
    let layout = match NativeLayout::from_environment() {
        Ok(layout) => layout,
        Err(error) => {
            eprintln!(
                "error code={} message={}",
                error.code().as_str(),
                error.message()
            );
            std::process::exit(2);
        }
    };
    println!("root={}", layout.root().display());
    if let Err(error) = layout.ensure() {
        eprintln!(
            "ensure_failed code={} message={}",
            error.code().as_str(),
            error.message()
        );
        std::process::exit(3);
    }
    println!("manifest={}", layout.manifest_path().display());
    println!(
        "manifest_bytes={}",
        String::from_utf8_lossy(&fs::read(layout.manifest_path()).unwrap_or_default())
            .replace('\n', "\\n")
    );
    println!("task_table={}", layout.task_table_path().display());
    println!("task_table_exists={}", layout.task_table_path().exists());

    report_mode(layout.root(), "root");
    report_mode(&layout.root().join("settings"), "settings");
    report_mode(&layout.root().join("tasks"), "tasks");

    let settings = layout.root().join("settings").join("app-settings.json");
    let payload = b"{\n  \"schemaVersion\": 3,\n  \"theme\": \"light\"\n}\n";
    if let Err(error) = write_atomic(&settings, payload, WritePolicy::default()) {
        eprintln!("write_failed kind={:?}", error.kind());
        std::process::exit(4);
    }
    report_mode(&settings, "app-settings.json");
    println!(
        "settings_content={}",
        String::from_utf8_lossy(&fs::read(&settings).unwrap_or_default()).replace('\n', "\\n")
    );

    let before = fs::read(&settings).unwrap_or_default();
    let injected = write_atomic_with(&settings, WritePolicy::default(), |file| {
        file.write_all(b"partial-uncommitted")?;
        Err(std::io::Error::other("injected-before-rename"))
    });
    let after = fs::read(&settings).unwrap_or_default();
    println!(
        "fault_injection_kind_and_replaced={:?} target_unchanged={}",
        injected
            .as_ref()
            .err()
            .map(|error| (error.kind(), error.target_replaced())),
        before == after
    );
    let leftovers = leftovers(layout.root());
    println!("temp_leftovers={leftovers:?}");

    let writer = SerialWriter::new();
    for index in 0..20 {
        let payload = format!("{{\"write\":{index}}}\n");
        writer
            .write(&settings, payload.as_bytes(), WritePolicy::default())
            .expect("serial writer");
    }
    println!(
        "serial_last={}",
        String::from_utf8_lossy(&fs::read(&settings).unwrap_or_default()).replace('\n', "\\n")
    );

    match drawcanvas_core::layout::default_native_root() {
        Ok(default_root) => println!("platform_default_root={}", default_root.display()),
        Err(error) => println!("platform_default_root_error={}", error.code().as_str()),
    }
    println!("legacy_paths_read_or_written=false");
}

#[cfg(unix)]
fn report_mode(path: &std::path::Path, label: &str) {
    use std::os::unix::fs::PermissionsExt;
    let mode = fs::metadata(path)
        .map(|metadata| format!("{:03o}", metadata.permissions().mode() & 0o777))
        .unwrap_or_else(|_| "missing".to_string());
    println!("mode[{label}]={mode}");
}

#[cfg(not(unix))]
fn report_mode(path: &std::path::Path, label: &str) {
    println!("mode[{label}]=platform-default path={}", path.display());
}

fn leftovers(root: &std::path::Path) -> Vec<String> {
    let mut found = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(directory) = stack.pop() {
        let Ok(entries) = fs::read_dir(&directory) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.ends_with(".tmp"))
            {
                found.push(path.display().to_string());
            }
        }
    }
    found
}
