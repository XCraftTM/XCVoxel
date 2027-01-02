# Changelog

All notable changes to XCVoxel. Versions follow [Semantic Versioning](https://semver.org).

## [Unreleased]

## [0.1.4] - 2027-01-02

> [!IMPORTANT]
> **Coming from 0.1.1, 0.1.2 or 0.1.3? Install this version by hand once.** Their "Restart to update" button crashes the launcher instead of updating it. Download the package for your system below and install it over the old version. Your instances, worlds and settings stay. From then on, updates work from inside the launcher again.

- "Restart to update" installs the new version and starts it, instead of crashing.

## [0.1.3] - 2027-01-02

- Shortcuts and the tray start a game with a small window that shows the progress and closes when the game opens. The launcher itself only opens if something goes wrong.
- An instance can be started several times, for example with different accounts: choose the account in the menu behind the three dots.
- Importing from another launcher asks whether to take over the play time, and no longer does so by itself.
- The play time page tells how much time came from other launchers or copies, and can remove it.
- On Linux and macOS, an instance is no longer reported as busy for a moment while another program starts.
- Error messages with several lines no longer overlap in the log.
- Updated D-Bus libraries on Linux.

## [0.1.2] - 2026-12-31

Fixes for everything a review of the whole program found. **Update if you use 0.1.1**, above all before you update a modpack or sync between computers.

> [!IMPORTANT]
> Device sync works in a new way. The first sync upgrades your sync folder, and 0.1.1 cannot use it afterwards, so update XCVoxel on every computer that syncs. Generated passphrases are stronger now: make a new sync folder if you want one.

### Your files are safe
- Device sync no longer deletes or reverts files after a restart, after something was deselected, or while a conflict is open. Worlds are synced as a whole, instances wait until their game is closed, and an instance that was deleted on another computer only goes here after you agree.
- Updating a modpack never deletes or overwrites your worlds, screenshots, server list or own mods, also after an import from Prism Launcher. Mods you updated yourself are no longer doubled, and files fetched in the browser stay.
- Installing a modpack can no longer change mods or configuration of other instances.
- Cancelling "Reset world" during its backup leaves the world alone. A reset keeps the game rules, and a new End has its dragon again.
- An instance is protected while its game runs or something changes it, no matter whether the window, the command line or an AI assistant does that, and also if the program that started the game is gone.
- Shared settings no longer reset the controls of new instances, keep a copy of files they replace, and leave an instance's own packs alone.
- Installing never overwrites another file of the same name.

### Security
- Archives cannot write outside of their folder on Windows.
- Encrypted sync folders cannot be switched to unencrypted from outside, and "Encrypt" needs a passphrase.
- AI assistants can only set harmless Java and game options and only install modpacks from stores or local files. Logs they read contain no tokens, user names or addresses.
- A new store can no longer replace another one or get its key. Keys of Solder stores are no longer saved in the cache, and each screenshot service has a key of its own.
- Downloads never switch from an encrypted to an unencrypted connection.
- Updated D-Bus libraries on Linux.

### Mods & Stores
- Mods and updates whose file is really made for another Minecraft version or loader are left out, and you are told why.
- Updates that would break another mod are held back reliably. Dependencies from another store are no longer installed twice.
- "Install missing" finds the right mod, for example Fabric Language Kotlin, and switches on what was only disabled.
- Mods for several loaders are checked for the loader you use, and version ranges of Forge and NeoForge are read correctly.
- Modpacks from GitHub can be installed, and CurseForge projects show up to 500 files instead of 50.
- Infinite scroll stops when a store fails and offers "Try again". "Hide installed items" fills its pages. The filter for release types only appears where it works.
- Optional files of modpacks that you tick are switched on.
- The import from the Minecraft Launcher finds "Latest release", Microsoft Store and old Forge profiles. Linked folders are copied when instances are imported.

### Sign-in, Network & Updates
- Starting an instance with its own account no longer changes the active account. An expired sign-in is explained and leads to the accounts.
- Games also start while Microsoft's servers have problems, and signing in with a code survives short interruptions.
- The proxy is used for updates and WebDAV too, "System" follows Windows and macOS, and addresses on this computer never go through it.
- A downloaded update stays when the window is closed, waits until games and other work are done, and on Linux never replaces the AppImage of another program. The Windows installer only closes the XCVoxel it replaces.

### Window & Log
- Downloads and other jobs go on while the window is closed, and their result is there when it opens again.
- "Hide XCVoxel" in the tray no longer ends the launcher, "Quit" asks if something is unfinished, and "Always minimize to tray" no longer ends after a game.
- Lines of the log can be selected and copied, also more than fit on the screen, and a line the diagnosis leads to is highlighted.
- The live log stays where you scrolled to. Long logs stay fast with a filter or line wrap, and very large log files show their end, where the crash is.
- Starting large modpacks no longer slows the window down with every line of the log.
- "Change version" no longer jumps to the newest Minecraft, warns before worlds are converted, and switches off components made for the old version.
- Pictures and skins that could not be loaded appear once the connection is back, and large screenshots no longer stay in memory.
- Pages no longer load again and again while you browse stores.

### Games & Java
- An instance is free as soon as its game ends, even if a command still runs afterwards, and a start can also be cancelled during the sign-in.
- "Automatic" keeps the graphics API you chose in the game. "Repair" also builds the files of Forge and NeoForge again.
- Looking for Java opens no console window, cannot hang, and picks the newest version correctly.
- Minecraft 1.12.2 and older no longer get a wrong Java option on macOS.
- XCVoxel starts even if its settings are damaged or come from a newer version, and says why if it cannot start.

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
