//! Canvas core for the stage-3 editor: pure geometry, view/interaction state
//! and save scheduling.
//!
//! These modules are used by the editor window (`crate::editor`); geometry and
//! interaction are wired, save scheduling is wired when the CoreApp adapter
//! lands.

pub mod geometry;
pub mod scheduler;
pub mod view;
