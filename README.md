# XCVoxel

A modular, high-performance, open-source Minecraft: Java Edition launcher written in Rust — combining modern, effortless visual UX with Prism-grade transparency, instance isolation, and open external-store extensibility.

## Highlights

- **Pure Rust & GPU-Accelerated UI:** Headless Rust workspace engine paired with a native `gpui` + `gpui-component` desktop shell.
- **XC Midnight Aqua Design System:** Deep blue-black surfaces paired with crisp Aqua (`#00E5FF`) and electric blue (`#1E90FF`) accents, modular `.toml` themes (`Midnight Aqua`, `Abyss OLED`, `Graphite Aqua`), and `Compact` / `Default` / `Touch` UI density modes.
- **Modular Store Architecture:** Built-in stores (Modrinth, CurseForge, FTB, ATLauncher, Technic/Solder, Hangar, GitHub Releases) share the exact same `StoreProvider` trait as user-added external stores (`xcstore-v1`, Modrinth-compatible endpoints, and sandboxed QuickJS `.xcvplugin` adapters).
- **2026 Minecraft Ready:** Native support for year-based releases (`26.1`–`26.4+`), Java 25 auto-provisioning, Generational ZGC presets, and per-instance Vulkan/OpenGL graphics toggles.
- **Privacy First:** Zero ads, zero telemetry, OS Keyring credential storage, and optional Portable Mode.

## Architecture & Roadmap

See [`docs/PLAN.md`](docs/PLAN.md) for the complete architecture specification, crate map, external store protocol design, and phased implementation roadmap.

## Development

Requirements: Rust `1.100+` (Edition 2024).

```bash
# Run all workspace unit & integration tests
cargo test --workspace

# Format & lint checks
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings

# Launch the desktop app
cargo run -p xcvoxel-ui
```

## License

Licensed under the [GNU General Public License v3.0](LICENSE) (`GPL-3.0-only`).
