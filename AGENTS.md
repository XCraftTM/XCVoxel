# AGENTS.md

Guide for contributors and AI agents working on **XCVoxel**.

## Project Overview

XCVoxel is a public, open-source (`GPL-3.0-only`) Minecraft: Java Edition launcher written in Rust (Edition 2024, Cargo Workspace Resolver 3). The master architecture and phased roadmap live in [`docs/PLAN.md`](docs/PLAN.md).

## Key Engineering Rules

1. **Language:** All code, comments, git commits, docs, and UI source keys are in **English**.
2. **Public-Clean Repository:** Never hardcode private/personal services, endpoints, API keys, or tokens. External and self-hosted stores are strictly configured by users at runtime via generic open protocols (`xcstore-v1`, Modrinth-compatible endpoints, or `.xcvplugin` plugins).
3. **Headless Core Separation:** All domain logic, networking, auth, metadata, storage, and process management must live in UI-agnostic crates (`crates/xcvoxel-*`). `crates/xcvoxel-ui` is a thin presentation shell only.
4. **Safety & Reliability:**
   - `#![forbid(unsafe_code)]` / workspace `unsafe_code = "deny"`.
   - Never log or store tokens/secrets in plaintext files; use OS Keyring (`keyring`).
   - All archive extractors must guard against path traversal (`..`, absolute paths, symlink escapes).
   - Write configuration files atomically (write temp file + rename) and run SQLite in WAL mode.
5. **Verification:** Always run before committing:
   ```bash
   cargo fmt --all -- --check
   cargo clippy --workspace --all-targets -- -D warnings
   cargo test --workspace
   ```

## Workspace Map

| Path | Responsibility |
| :--- | :--- |
| `crates/xcvoxel-core` | Shared domain models, `McVersion` parser/comparator (legacy + 26.x), paths & Portable Mode, config schema, `.toml` theme & locale loaders |
| `crates/xcvoxel-db` | SQLite persistence (WAL mode, migrations, instances, groups, stores, metadata cache, playtime) |
| `crates/xcvoxel-net` | Concurrent HTTP/2 downloader, per-host rate limiting, checksums, SQLite ETag cache, CAS blob store |
| `crates/xcvoxel-meta` | Mojang Piston Meta v2 models, OS/arch/feature rule evaluator, offline-capable resolver |
| `crates/xcvoxel-java` | Cross-platform JVM discovery and Mojang/Adoptium auto-provisioning (Java 8–25) |
| `crates/xcvoxel-auth` | Microsoft OAuth2 Device Code/XBL/XSTS/MC auth, Offline UUID provider, OS Keyring vault |
| `crates/xcvoxel-launch` | Instance preparation, safe natives extraction, JVM presets, 26.x GPU toggle, process runner & crash hints |
| `crates/xcvoxel-ui` | Native GPUI (`gpui-kit`) desktop shell, XC Midnight Aqua theme bridge, views, async runtime bridge |
| `themes/` | Bundled `.toml` themes (`midnight-aqua`, `abyss-oled`, `graphite-aqua`) |
| `locales/` | Bundled translations (`en.toml`, `de.toml`) |
| `docs/PLAN.md` | Master architecture & phased implementation roadmap |
