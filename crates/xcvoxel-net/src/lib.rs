//! Concurrent HTTP/2 download engine, per-host rate limiting, checksum verification,
//! signatures, and Content-Addressable Storage (CAS) with hardlink/reflink deduplication.

pub mod cas;
pub mod client;
pub mod error;
pub mod hash;
pub mod rate_limit;
pub mod signature;

pub use cas::CasStore;
pub use client::{
    DownloadProgress, DownloadRequest, Headers, NetClient, SECRET_QUERY, USER_AGENT, from_disk,
    is_from_disk,
};
pub use error::{NetError, NetResult, OFFLINE};
pub use hash::{
    ExpectedHash, FileHashes, HashAlgorithm, StreamHasher, curseforge_fingerprint, hash_bytes,
    hash_file, verify_file,
};
pub use rate_limit::HostRateLimiter;
pub use signature::verify_signature;
