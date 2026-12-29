# XCVoxel

An open-source launcher for Minecraft: Java Edition, written in Rust. Easy to use like the Modrinth App, with the depth of Prism Launcher, and open for stores of your own.

**NOT AN OFFICIAL MINECRAFT PRODUCT. NOT APPROVED BY OR ASSOCIATED WITH MOJANG OR MICROSOFT.**

![Library with instances in categories](docs/images/library.png)

## What it does

- **Instances** with their own mods, worlds and settings, sorted into categories by drag and drop. All common mod loaders: Fabric, Quilt, NeoForge, Forge, LiteLoader, Cleanroom, Legacy Fabric, Babric and Ornithe — with per-instance accounts, selective duplication, storage breakdown, repair and modpack unlinking.
- **Old and new versions** of Minecraft, up to 26.x. Automatic Java installation, per-instance graphics API (Vulkan or OpenGL), editable Prism-format components (including OptiFine and Java agents), and extra compatible Minecraft versions for mods and updates.
- **Mods, modpacks, resource packs, shaders, data packs and worlds** from Modrinth, CurseForge, FTB, ATLauncher, Technic and GitHub, searched together or individually. Rich filters ("Depends on", "Hide installed" with page backfilling, unlockable version/loader overrides, optional infinite scroll), multi-select installs with dependency review, conflict checks, update channels and one-click rollback.
- **Your own stores & plugins:** paste an address for [`xcstore-v1`](docs/specs/xcstore-v1.md) or Modrinth-compatible servers, or add custom stores, themes, locales and hooks via sandboxed [plugins](docs/specs/plugin-api.md).
- **Sync everywhere:** local sync profiles share options, keybinds, servers and client mod configs across instances, and an optional cross-device sync vault (Sync Folder or WebDAV, with optional Argon2id + XChaCha20-Poly1305 end-to-end encryption and rollback backups) keeps setups in sync across machines.
- **Moving over:** imports instances from Prism Launcher, MultiMC, the Modrinth App, the CurseForge App and Mojang's launcher, and imports/exports `.mrpack`, CurseForge ZIP, Prism ZIP, packwiz and `.xcvpack` (plus drag-and-drop for mods, packs, worlds, modpacks and plugins).
- **Worlds, servers & screenshots:** copy worlds between instances, reset dimensions, manage and restore backups in one click, check live server status, and browse a global screenshot gallery with optional direct image upload.
- **Crash diagnosis & culprit search:** automatic root-cause analysis of logs and crash reports, regex log search, sanitized sharing to mclo.gs, and a binary-search culprit finder to isolate crashing mods.
- **Skins, capes & system tray:** animated 3D skin preview with file, player-name and URL import, custom accent & background theme colors, HTTP/SOCKS5 proxy support, and a configurable system tray icon for quick-launching pinned instances.
- **AI assistants & CLI:** built-in `xcvoxel-cli` and Model Context Protocol (MCP) server for Claude, Claude Code, Codex, Copilot, Cursor, Antigravity and Windsurf.
- **Offline-ready, portable, private:** works offline with cached files, no ads, no telemetry.

The interface is available in English and German, with bundled themes, custom theme colors and three UI sizes.

![Search for mods with filters](docs/images/discover.png)

![Mods of an instance, with switches and updates](docs/images/content.png)

## Your account

To play, sign in with a Microsoft account that owns Minecraft: Java Edition (via direct browser login, device code or QR code). XCVoxel verifies ownership with Mojang's services before a game can start. There are no offline or guest accounts.

- You enter your password on Microsoft's own page. XCVoxel never sees it.
- The sign-in goes straight to Microsoft, Xbox Live and Mojang, without a server in between. The developer gets no data about you.
- Tokens are kept in the keyring of your system, never in files or logs. Removing the account in the settings deletes them.
- When you have no internet, you can go on playing with the account that was checked before.
- The game itself is downloaded from Mojang's servers. XCVoxel does not contain or pass on any part of it.

## Install

Quick downloads for the latest release (**v0.1.0**) — or browse all packages and checksums ([`SHA256SUMS.txt`](https://github.com/XCraftTM/XCVoxel/releases/latest/download/SHA256SUMS.txt)) on the [releases page](https://github.com/XCraftTM/XCVoxel/releases/latest):

| Platform | Architecture | Download | Auto-updates |
| :--- | :--- | :--- | :---: |
| **Windows** (Installer) | x64 / ARM64 | [x64 (.exe)](https://github.com/XCraftTM/XCVoxel/releases/latest/download/xcvoxel_0.1.0_x64-setup.exe) · [ARM64 (.exe)](https://github.com/XCraftTM/XCVoxel/releases/latest/download/xcvoxel_0.1.0_arm64-setup.exe) | Yes |
| **Windows** (Portable) | x64 / ARM64 | [x64 (.zip)](https://github.com/XCraftTM/XCVoxel/releases/latest/download/xcvoxel_0.1.0_x64_portable.zip) · [ARM64 (.zip)](https://github.com/XCraftTM/XCVoxel/releases/latest/download/xcvoxel_0.1.0_arm64_portable.zip) | Yes |
| **macOS** (12+) | Universal (Apple Silicon & Intel) | [Universal (.dmg)](https://github.com/XCraftTM/XCVoxel/releases/latest/download/XCVoxel_0.1.0_universal.dmg) | Yes |
| **Linux** (AppImage) | x86_64 / ARM64 | [x86_64 (.AppImage)](https://github.com/XCraftTM/XCVoxel/releases/latest/download/xcvoxel_0.1.0_x86_64.AppImage) · [ARM64 (.AppImage)](https://github.com/XCraftTM/XCVoxel/releases/latest/download/xcvoxel_0.1.0_aarch64.AppImage) | Yes |
| **Linux** (Flatpak) | x86_64 / ARM64 | [x86_64 (.flatpak)](https://github.com/XCraftTM/XCVoxel/releases/latest/download/xcvoxel_0.1.0_x86_64.flatpak) · [ARM64 (.flatpak)](https://github.com/XCraftTM/XCVoxel/releases/latest/download/xcvoxel_0.1.0_aarch64.flatpak) | Manual |
| **Linux** (Debian / Ubuntu) | amd64 / arm64 | [amd64 (.deb)](https://github.com/XCraftTM/XCVoxel/releases/latest/download/xcvoxel_0.1.0_amd64.deb) · [arm64 (.deb)](https://github.com/XCraftTM/XCVoxel/releases/latest/download/xcvoxel_0.1.0_arm64.deb) | Manual |
| **Linux** (Fedora / openSUSE) | x86_64 / aarch64 | [x86_64 (.rpm)](https://github.com/XCraftTM/XCVoxel/releases/latest/download/xcvoxel-0.1.0-1.x86_64.rpm) · [aarch64 (.rpm)](https://github.com/XCraftTM/XCVoxel/releases/latest/download/xcvoxel-0.1.0-1.aarch64.rpm) | Manual |

> **First run on Windows / macOS:** Packages are not signed with a paid certificate yet, so Windows SmartScreen or macOS Gatekeeper may show a warning on the first launch.

An empty file called `portable.txt` next to the program keeps all data in a folder beside it.

### Build from source

Requires [Rust](https://rustup.rs) 1.100 or newer (on Linux, also install the development packages listed in [`ci.yml`](.github/workflows/ci.yml)):

```bash
git clone https://github.com/XCraftTM/XCVoxel
cd XCVoxel
cargo run --release -p xcvoxel-ui
```

### CurseForge

CurseForge only answers requests with an API key. Builds without a key of their own ask for yours, which you get for free at [console.curseforge.com](https://console.curseforge.com).

## Command line

```bash
xcvoxel-cli create 1.21.1 --name Survival --loader fabric
xcvoxel-cli install Survival sodium
xcvoxel-cli component add PvP OptiFine_1.8.9_HD_U_M5.jar
xcvoxel-cli launch Survival
xcvoxel-cli import my-pack.mrpack
```

`xcvoxel-cli --help` shows all commands. With `--json`, they print data for scripts. The program is next to the launcher, and *Settings → AI & command line* makes it known to all terminals on Windows. In the AppImage, it is `XCVoxel.AppImage cli`, and with Flatpak `flatpak run --command=xcvoxel-cli dev.xcrafttm.xcvoxel`.

## AI assistants

An assistant can find out why an instance crashes, or put a modpack together. *Settings → AI & command line* connects Claude, Claude Code, Codex, GitHub Copilot, Cursor, Antigravity and Windsurf with a switch. All others that know the [Model Context Protocol](https://modelcontextprotocol.io) need this entry, with the full path of the program:

```json
{ "mcpServers": { "xcvoxel": { "command": "xcvoxel-cli", "args": ["mcp"] } } }
```

## Develop

```bash
cargo run -p xcvoxel-ui
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all -- --check
```

| Read | About |
| :--- | :--- |
| [AGENTS.md](AGENTS.md) | Rules for the code and a map of the crates |
| [docs/PLAN.md](docs/PLAN.md) | Architecture, and what is done and open |
| [docs/specs/](docs/specs) | Formats for stores, plugins, instances and packs |
| [packaging/README.md](packaging/README.md) | Building packages and publishing versions |

## License

[GPL-3.0-only](LICENSE). Icons, fonts and other parts by third parties are listed in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

Forge and NeoForge are installed with their own installers. If you use Forge, please consider [supporting the project](https://www.patreon.com/LexManos).

## Contact

XCVoxel is developed and published by [XCraftTM](https://github.com/XCraftTM), who is responsible for it. Mojang and Microsoft are not, so please do not ask them for help with it.

- Bugs and feature requests: [GitHub Issues](https://github.com/XCraftTM/XCVoxel/issues)
- Security vulnerabilities: see [SECURITY.md](SECURITY.md)
