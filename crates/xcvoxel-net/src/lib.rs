//! Concurrent HTTP/2 download engine, per-host rate limiting, checksum verification,
//! and Content-Addressable Storage (CAS) with hardlink/reflink deduplication.

pub mod cas;
pub mod client;
pub mod error;
pub mod hash;
pub mod rate_limit;

pub use cas::CasStore;
pub use client::{DownloadProgress, DownloadRequest, NetClient};
pub use error::{NetError, NetResult};
pub use hash::{ExpectedHash, HashAlgorithm, hash_bytes, hash_file, verify_file};
pub use rate_limit::HostRateLimiter;
