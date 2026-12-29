# Changelog

All notable changes to XCVoxel. Versions follow [Semantic Versioning](https://semver.org).

## [Unreleased]

## [0.1.1] - 2026-12-30

### Fixed & Improved
- Remember the main window's maximized state and last non-maximized size across restarts and system tray restores. Window dimensions are only recorded and restored while not maximized, preventing oversized restore issues.
- Terminate running `xcvoxel` and `xcvoxel-cli` (including MCP server) processes before replacing or uninstalling files in the Windows NSIS installer/uninstaller and the built-in self-updater (Windows portable, macOS `.app`, Linux AppImage), while keeping running Minecraft games untouched.

## [0.1.0] - 2026-12-29

The first public release of XCVoxel (`0.1.0`).

> [!NOTE]
> The Windows and macOS packages are not signed with a paid certificate yet. Windows SmartScreen and macOS Gatekeeper may show a warning on the first run; you can confirm and launch normally.

### Play & Instances
- Instances in drag-and-drop categories with sorting, loader filters, icons and backgrounds from Minecraft or your own pictures, notes and playtime tracking.
- Per-instance account override, selective duplication (pick groups or individual files/folders), storage breakdown bar per instance, repair and modpack unlinking.
- Desktop and Start menu shortcuts that launch directly into an instance, a world or a server.
- Fabric, Quilt, NeoForge, Forge, LiteLoader, Cleanroom, Legacy Fabric, Babric and Ornithe, from classic Minecraft versions up to 26.x, with a searchable loader version picker.
- Extra compatible Minecraft versions per instance (for example accepting `26.4` mods and updates on a `26.4.1` instance).
- Automatic Java installation (Mojang or Adoptium) or custom Java per Minecraft version range, plus full JVM, memory, window, log, command, environment and graphics API (Vulkan/OpenGL) options.
- Editable instance components: Minecraft, LWJGL, mod loader, OptiFine, LiteLoader alongside Forge, JAR patches, Java agents and Prism-format JSON components.
- LegacyFix repairs skins, sounds and servers on versions before 1.7.6.
- Offline play for anything already downloaded, with clear indicators for online-only actions.
- Closing the launcher keeps running games alive and keeps tracking playtime, with an optional system tray icon for quick-launching pinned instances and controlling running games.
- Log and crash diagnosis: root-cause explanations, suspicious mods, changes since the last clean run and grouped warnings/errors, plus regex search, auto-scroll toggle, configurable line limit and sanitized sharing to mclo.gs.
- Automatic binary-search culprit finder to isolate crashing mods.
- Playtime history over 7 days, 30 days or 12 months globally and per instance.

### Content & Stores
- Search Modrinth, CurseForge, FTB, ATLauncher, Technic and GitHub together or individually for mods, modpacks, resource packs, shaders, data packs and worlds.
- Rich filters including version, loader, release type, categories, licenses, exclusions, "Depends on" (Required / Optional / Any), "Hide installed items" with automatic page backfilling and accurate counts, plus a Lock/Unlock toggle to override version and loader filters inside an instance.
- Optional infinite scroll in Discover (under *Settings → Appearance*) with exact scroll position restoration when returning from a project page.
- Multi-select install and updates with dependency review, conflict detection, release-channel selection (Release / Beta / Alpha), version pinning and one-click rollback.
- Automatic recognition and updating of manually added or imported files, MC-version compatibility warnings, mod list export (Markdown, HTML, CSV, plain text) and browser download pickup for CurseForge opt-out files.
- Full drag-and-drop import for mods, packs, worlds (including unzipped folders), modpacks and plugins.
- Import from Prism Launcher, MultiMC, Modrinth App, CurseForge App and Mojang's launcher, and import/export for `.mrpack`, CurseForge ZIP, Prism ZIP, packwiz and `.xcvpack`.
- Worlds with copy-to-instance, dimension/world reset, managed backup list with 1-click restore and data packs, plus server list with live status.
- Global and per-instance screenshot galleries grouped by day, month or year, with search, sorting and optional direct upload (custom HTTP, ImgBB, Imgur).

### Sync, Stores & Plugins
- Local cross-instance sync profiles sharing options, keybinds, servers and selected client mod configs across instances.
- Cross-device sync vault via Sync Folder or WebDAV with optional Argon2id + XChaCha20-Poly1305 end-to-end encryption, custom file/folder selection, 3-way merge and rollback backups.
- Custom stores via [`xcstore-v1`](docs/specs/xcstore-v1.md) or Modrinth-compatible servers, plus sandboxed QuickJS [plugins](docs/specs/plugin-api.md) for custom APIs, hooks, themes and locales.
- Deep links from Modrinth and CurseForge open directly in XCVoxel.

### Accounts & Skins
- First-run setup for language, theme and Microsoft sign-in.
- Direct browser OAuth login (PKCE via `localhost`), device-code and QR-code sign-in for phones, and fast switching across multiple accounts. Games only launch with an account that owns Minecraft: Java Edition.
- Skin library with animated 3D preview, cape selection and import from files, player names or URLs.

### Launcher
- Custom accent and background theme colors with saving as reusable user themes, plus three bundled themes, three UI sizes and English/German translations.
- Browser-like Back/Forward navigation with mouse side buttons, right-click menus, middle-click scrolling, smooth mouse-wheel scrolling, configurable animations and skeleton loading states.
- Background auto-updates with signed Stable and Nightly release channels.
- HTTP and SOCKS5 proxy settings, deduplicated downloads, clearable store cache and recycle-bin deletion with safety prompts where no recycle bin exists.
- Built-in CLI (`xcvoxel-cli`) and Model Context Protocol (MCP) server with one-click setup for Claude, Claude Code, Codex, GitHub Copilot, Cursor, Antigravity and Windsurf.
- Packages for Windows, macOS and Linux (x64 & ARM64): installer, portable ZIP, DMG, AppImage, Flatpak, `.deb` and `.rpm`.
- Portable mode, no ads, no telemetry.
