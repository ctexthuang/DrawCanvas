//! Probe synthetic media fixtures for the stage-2 report.
//!
//! Run from the repository root:
//! ```sh
//! ./.local-data/media_probe .local-data/spike-media/<uuid>.mp4 ...
//! ```

use drawcanvas_core::media::probe_file;
use std::path::Path;

fn main() {
    let mut args = std::env::args().skip(1).peekable();
    if args.peek().is_none() {
        eprintln!("usage: media_probe <file>...");
        std::process::exit(2);
    }
    for argument in args {
        let path = Path::new(&argument);
        match probe_file(path) {
            Ok(probe) => println!(
                "file={}\tkind={:?}\tcontainer={}\tcodec={}\tbytes={}",
                path.display(),
                probe.kind,
                probe.container,
                probe.codec.unwrap_or_else(|| "none".to_string()),
                probe.bytes
            ),
            Err(error) => println!(
                "file={}\terror={}\treason={}",
                path.display(),
                error.code().as_str(),
                error.reason()
            ),
        }
    }
}
