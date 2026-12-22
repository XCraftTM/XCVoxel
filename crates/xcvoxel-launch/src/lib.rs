//! Minecraft instance preparation, JVM flag composition, graphics backend patching,
//! native library extraction, and async process execution with live log streaming.

pub mod error;
pub mod jvm;
pub mod options;
pub mod prepare;
pub mod runner;

pub use error::{LaunchError, LaunchResult};
pub use jvm::{
    CrashHint, JvmPreset, analyze_crash_hint, build_gc_flags, join_classpath,
    substitute_placeholders,
};
pub use options::apply_graphics_backend_option;
pub use prepare::{LaunchStage, PrepareConfig, PreparedLaunch, prepare_vanilla_instance};
pub use runner::{
    LaunchEvent, LogStream, RunningInstanceHandle, build_command_args, spawn_prepared_instance,
};
