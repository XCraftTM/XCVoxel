//! Prepares and starts instances, streams their log and explains crashes.

pub mod crash;
pub mod error;
mod files;
pub mod jvm;
pub mod log_share;
pub mod messages;
pub mod options;
pub mod prepare;
pub mod runner;
pub mod sync;
mod system;
pub mod trace;

pub use crash::{CrashAction, CrashHint, CrashKind, analyze_crash, find_causes, read_crash_report};
pub use error::{LaunchError, LaunchResult, NEEDS_ROSETTA};
pub use jvm::JvmPreset;
pub use log_share::{scrub_log, share_log};
pub use messages::{Header, Level, MessageGroup, group_messages};
pub use options::apply_graphics_backend_option;
pub use prepare::{
    LaunchStage, PrepareConfig, PreparedLaunch, QuickPlay, client_file, prepare_instance,
};
pub use runner::{
    LaunchEvent, LogStream, RunningInstanceHandle, build_command_args, start_prepared_instance,
};
pub use sync::{
    SyncReport, install_dev_build, pull_profile, pull_shared_files, push_profile,
    push_shared_files, seed_profile_from_instance,
};
pub use system::free_memory_mb;
pub use trace::{Exception, Frame, Trace, last_exception};
