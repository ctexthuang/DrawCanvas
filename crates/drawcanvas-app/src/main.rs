mod canvas;
mod editor;
mod palette;
mod prototype;

fn main() {
    // The stage-2 evidence prototype stays reachable as an explicit spike entry;
    // the default binary is the real editor window.
    let spike = std::env::args().any(|arg| arg == "--spike");
    if spike {
        prototype::run();
    } else {
        editor::run();
    }
}
