# Changelog

All notable changes to **XCVoxel** are documented in this file.

## Unreleased

### Added
- **Phase 1 Core Minecraft Engine:**
  - `xcvoxel-net`: Concurrent HTTP/2 download engine with exponential backoff retries, per-host token-bucket rate limiting, SHA-1/SHA-256/SHA-512/MD5 verification, SQLite ETag/TTL offline cache, and CAS blob store with reflink/hardlink deduplication.
  - `xcvoxel-meta`: Mojang Piston Meta v2 client & rule evaluator supporting legacy `1.x` and modern `26.x` releases (`26.4.1` / Java 25, `1.21.11` / Java 21).
  - `xcvoxel-java`: Cross-platform JVM auto-discovery and one-click auto-provisioning via Mojang Java Runtime Manifest and Eclipse Adoptium API v3 (Java 8, 17, 21, 25).
  - `xcvoxel-auth`: Microsoft OAuth2 Device Code -> Xbox Live -> XSTS -> Minecraft Services authentication with OS Keyring secret isolation, silent refresh, and standard Offline UUID profiles.
  - `xcvoxel-launch`: Isolated Vanilla instance preparation, path-traversal-guarded natives extraction, Generational ZGC / G1GC / Low-RAM JVM presets, Minecraft 26.x `options.txt` Vulkan/OpenGL backend switching, live stdout/stderr streaming, crash hint detection, playtime tracking, and instant Force Kill.
  - `xcvoxel-ui`: Non-blocking Tokio runtime bridge, live Mojang version picker, real Launch/Kill/Logs Console with 1-click OpenGL crash recovery, live Downloads queue, Accounts manager, and Java Runtimes & Memory settings.
- Drag-and-drop instance categories and profiles with mandatory mod-loader default icons and 27 bundled full-color SVG icons.
- Phase 0 foundation: Rust Edition 2024 Cargo workspace, GPL-3.0-only license, CI workflow, and master plan (`docs/PLAN.md`).
- `xcvoxel-core`: paths & Portable Mode detection, 2026+ & legacy `McVersion` parser/comparator, launcher config schema, modular `.toml` theme loader, and locale loader.
- `xcvoxel-db`: SQLite persistence layer (WAL mode, versioned migrations, instance/store/playtime/cache repositories).
- `xcvoxel-ui`: Native GPU-accelerated `gpui` + `gpui-component` desktop shell styled in the **XC Midnight Aqua** design system (`Midnight Aqua`, `Abyss OLED`, `Graphite Aqua`) with live theme switching, UI density scaling, Play hub, Discover preview, Stores & Plugins view, and Settings.
