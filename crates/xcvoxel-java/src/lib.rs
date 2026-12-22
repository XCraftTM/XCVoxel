//! Java Runtime (JVM) auto-discovery and auto-provisioning via Mojang Runtime Manifest
//! and Eclipse Adoptium API v3.

pub mod detect;
pub mod error;
pub mod provision;

pub use detect::{
    JavaInstallation, detect_installations, parse_java_major, probe_java_executable,
    select_best_runtime, select_exact_runtime,
};
pub use error::{JavaError, JavaResult};
pub use provision::{
    MOJANG_JAVA_RUNTIME_MANIFEST, component_for_java_major, ensure_java_runtime,
    provision_adoptium_runtime, provision_mojang_runtime,
};
