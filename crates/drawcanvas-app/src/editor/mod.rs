//! Stage-3 editor path: the real document window.
//!
//! `main` starts this window by default; `--spike` keeps the stage-2 prototype
//! as an explicit entry. `core_backend` owns the real `CoreApp` on a background
//! worker; when the data root or core handle cannot be built, the view falls
//! back to `UnavailableBackend` and reports every action as not executed.

mod app_assets;
pub mod app_shell;
pub mod commands;
pub mod core_backend;
pub mod flow;
pub mod generation;
mod input_frame;
pub mod model;
pub mod model_panel;
mod recent_projects;
pub mod scene;
mod view;

pub use view::run;
