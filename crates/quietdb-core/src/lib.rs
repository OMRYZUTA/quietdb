//! QuietDB core: database drivers, SQL generation, export/import and the
//! command API shared by the desktop app and the dev bridge.

pub mod ai;
pub mod api;
pub mod diag;
pub mod dialect;
pub mod driver;
pub mod error;
pub mod export;
pub mod format;
pub mod history;
pub mod import;
mod jsonl;
pub mod model;
pub mod sqlgen;
pub mod sqltext;
pub mod store;

pub use api::App;
pub use error::{Error, Result};
