# Changelog

All notable changes to **XCVoxel** are documented in this file.

## Unreleased

### Added
- Phase 0 foundation: Rust Edition 2024 Cargo workspace, GPL-3.0-only license, CI workflow, and master plan (`docs/PLAN.md`).
- `xcvoxel-core`: paths & Portable Mode detection, 2026+ & legacy `McVersion` parser/comparator, launcher config schema, modular `.toml` theme loader, and locale loader.
- `xcvoxel-db`: SQLite persistence layer (WAL mode, versioned migrations, instance/store/playtime/cache repositories).
- `xcvoxel-ui`: Native GPU-accelerated `gpui` + `gpui-component` desktop shell styled in the **XC Midnight Aqua** design system (`Midnight Aqua`, `Abyss OLED`, `Graphite Aqua`) with live theme switching, UI density scaling, Play hub, Discover preview, Stores & Plugins view, and Settings.
