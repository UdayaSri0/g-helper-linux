//! Pure domain model (no hardware I/O).

/// Base source revision at compilation; local uncommitted changes may be present.
pub const BUILD_COMMIT: &str = env!("ROG_HELPER_BUILD_COMMIT");

pub mod config;
pub mod cpu_control;
pub mod daemon_api;
pub mod dbus_keys;
pub mod error;
pub mod model;
pub mod policy;
pub mod power_freshness;
pub mod privileged;
pub mod setup;
pub mod storage;
pub mod thermal_diagnostics;
pub mod thermal_history;
pub mod thermal_notifications;
pub mod thermal_safety;

pub use config::*;
pub use cpu_control::*;
pub use daemon_api::*;
pub use dbus_keys::*;
pub use error::{ErrorCategory, RogError, RogResult, ValidationWarning};
pub use model::*;
pub use policy::*;
pub use power_freshness::*;
pub use privileged::*;
pub use setup::*;
pub use storage::*;
pub use thermal_diagnostics::*;
pub use thermal_history::*;
pub use thermal_notifications::*;
pub use thermal_safety::*;
