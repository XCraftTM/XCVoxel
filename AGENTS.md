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

Lower crates never depend on higher ones. `xcvoxel-app` is the only door for the interface and the command line.

| Path | Responsibility |
| :--- | :--- |
| `crates/xcvoxel-core` | Domain models, `McVersion`, paths and portable mode, config, options of games (`options.rs`), themes, translations, guarded ZIP access, atomic writes |
| `crates/xcvoxel-db` | SQLite (WAL, migrations): instances, categories, stores, playtime, HTTP cache |
| `crates/xcvoxel-net` | Downloads with progress, retries and checksums, rate limits per host, HTTP cache, blob store, signatures, whether there is a connection |
| `crates/xcvoxel-meta` | Metadata of Minecraft and all mod loaders, installers of Forge and NeoForge, rules, launch profiles |
| `crates/xcvoxel-java` | Finds Java and installs it from Mojang or Adoptium |
| `crates/xcvoxel-auth` | Microsoft sign-in, ownership of the game, profile and skins, keyring |
| `crates/xcvoxel-launch` | Prepares and starts games, watches the process, explains crashes, local sync profiles |
| `crates/xcvoxel-instance` | What is in an instance: mods and their metadata, content index, components, worlds, servers, screenshots, logs, `instance.toml` |
| `crates/xcvoxel-store` | `StoreProvider`, registry and combined search, dependencies, updates, installing content |
| `crates/xcvoxel-store-builtin` | Modrinth, CurseForge, FTB, ATLauncher, Technic, GitHub, `xcstore-v1` |
| `crates/xcvoxel-plugin` | Sandboxed QuickJS plugins |
| `crates/xcvoxel-pack` | Reads, installs, updates and exports modpacks, copies instances of other launchers |
| `crates/xcvoxel-sync` | Cross-device sync vault (content-addressed blobs, optional Argon2id + XChaCha20-Poly1305 E2EE, Sync Folder & WebDAV backends, 3-way merge, rollback backups) |
| `crates/xcvoxel-update` | Signed releases of the launcher and how each kind of installation is replaced |
| `crates/xcvoxel-app` | `Launcher`: everything the program can do, one method each |
| `crates/xcvoxel-cli` | Command line and MCP server |
| `crates/xcvoxel-ui` | The window, built with GPUI (`gpui-kit`) |
| `xtask/` | `cargo xtask`: update keys, release files, list of licenses |
| `assets/`, `themes/`, `locales/` | Icons, fonts and logo, bundled themes, translations |
| `plugins/`, `sdk/` | Example plugins, types for plugin authors |
| `packaging/` | Installer, desktop files, icons. How to publish: [`packaging/README.md`](packaging/README.md) |
| `docs/PLAN.md`, `docs/specs/` | Architecture and what is open, formats for stores, plugins and instances |

## Good to know

- **Work can be cancelled at any await.** Files go into `Launcher::staging()` first, and new instances get their folder from `new_instance_dir()`, so nothing half done is left behind (`xcvoxel-app/src/unfinished.rs`). Steps that change an instance run in one `blocking` call to their end.
- **No way to play without an account that owns the game.** Mojang only approves launchers that make sure of this. So there are no offline accounts and no switch that turns the check off, not even for tests. Those that start real games call `xcvoxel-launch` themselves (`tests/live_launch.rs`).
- **Whoever changes files of an instance holds it** (`xcvoxel-app/src/busy.rs`): `Launcher::change` for blocking work, `hold` for the rest. It works across programs and is not reentrant. Worlds are changed through `xcvoxel-app/src/worlds.rs`, mods and packs through `content.rs`.
- **Files are never written through hard links.** Downloads can be links to one shared file. Unpacking and copying replace files instead of writing into them, and only files nobody edits are linked (`CasStore::is_shareable`).
- **Downloaded mods are inspected before they are placed** (`xcvoxel-store/src/install.rs`), because stores are sometimes wrong about what a file is made for.
- **Device sync** compares versions per device (`xcvoxel-sync/src/engine.rs`). A missing entry says nothing, only one marked as deleted does. What takes part and how it is replaced is in `xcvoxel-app/src/sync_files.rs`.
- **CurseForge answers are never cached or saved.** Its terms forbid it.
- **Nothing of Minecraft is part of the repository.** Icons with items and blocks are drawn on the user's computer (`xcvoxel-app/src/render.rs`, `game_pictures.rs`), skins are loaded from Mojang.
- **Files of instances are deleted with `Deletion`** (`xcvoxel-app/src/deletion.rs`), and from the interface with `XcVoxelShell::delete`. Windows does not move a folder while a file manager shows something inside of it, so the entries are moved one by one then. Where there is no recycle bin, the user is asked first.
- **Crashes are explained in two steps.** `xcvoxel-launch` reads the text (`crash.rs`, `trace.rs`, `messages.rs`) and knows nothing about installed mods. `xcvoxel-app/src/diagnosis.rs` adds them: who owns a class (`xcvoxel-instance/src/mod_classes.rs`), what changed, and how suspicious each mod is. A new kind of crash needs a `CrashKind`, a text in `locales/`, and a test with a real report.
- **Buttons for actions that need the internet** get `.needs_internet(state)`, and errors are shown through `LauncherState::explain`.
- **Official builds** get `XCVOXEL_UPDATE_URL` (and optionally `XCVOXEL_NIGHTLY_UPDATE_URL`), `XCVOXEL_UPDATE_KEY`, and `XCVOXEL_BUILD_CHANNEL` / `XCVOXEL_BUILD_VERSION` / `XCVOXEL_BUILD_COMMIT` / `XCVOXEL_BUILD_TIMESTAMP` at compile time. Without URL and key, the launcher does not look for updates. CurseForge always needs a key of the user's own. `XCVOXEL_MSA_CLIENT_ID` replaces the client id for the Microsoft sign-in.
- **Other systems:** the workflow "Try" is started by hand, uses the launcher on macOS and on ARM (`.github/try.py`), starts real games there and keeps the pictures. Processors differ in more than their name: `LaunchProfile::arch` says what a game runs as, and Java has to fit that.
- **Flatpak** hides the folders of other programs. `user_data_dir()` knows where they are, `is_flatpak()` tells whether it matters.
- **A new kind of loader or store needs a migration of the database**, even an empty one, so older versions refuse the data instead of misreading it.
- **Tests that need the network** are ignored by default. Those in `xcvoxel-launch/tests/live_launch.rs` start real games:
  ```bash
  cargo test -p xcvoxel-launch --test live_launch fabric_26_4 -- --ignored --nocapture
  ```

## UI Crate Map (`crates/xcvoxel-ui/src`)

| Path | Responsibility |
| :--- | :--- |
| `reorder.rs` | Moving entries of a list or grid with the mouse |
| `list_keys.rs` | Moving through a list with the arrow keys and marking entries |
| `middle_scroll.rs`, `smooth_scroll.rs` | Scrolling with the middle mouse button, and smoothly with the wheel |
| `motion.rs` | Everything that moves: pages, highlights, tiles, pictures. New movements use it, so they follow the setting for animations and stop when nothing happens |
| `skeleton.rs` | Outlines of lists and pages while they load. There are no spinners in places that have a shape |
| `rich_text.rs` | Markdown and HTML of descriptions |
| `state.rs` | `LauncherState`: everything the views show, without GPUI types where possible (unit tested) |
| `shell.rs` | Root view, key bindings, jobs, background events, messages |
| `main_window.rs` | Opens the window again while games or jobs run without it, decides when the launcher ends (`ends`), restarts after an update. `XcVoxelShell` is the same for all windows; work that needs a window goes through `in_window` |
| `start_window.rs` | Small window for games started by a shortcut or the tray, which closes when the game has its own. It shows the same `XcVoxelShell`, so the main window can open at any time |
| `tray.rs` | System tray icon (`tray-icon`, pure-Rust `ksni` on Linux), quick-launch pinned instances, close-to-tray |
| `backend.rs` | Runs work on Tokio and brings results back to the views. `ask` is for questions to stores: the old answer from the disk comes first, then the new one |
| `chrome.rs` | Title bar with the way to the page, left rail |
| `components.rs` | Shared building blocks (`pressable`, `pickable_entry`, `segmented`, `card`, `setting_row`, ...). Lengths go through `u(px)` so they follow the interface size. Use `button`, `switch`, `checkbox` and `MenuItem` instead of the library's, which have no pointing hand; Clippy checks that. Texts like "3 h ago" go through `time_ago` or `exact_time`, and things to choose from get their highlight with `hover_unless`. Menus are a `Menu`, which opens behind the three dots of a `more_button` and with a right click on the whole element. Lists get their scroll bar from `list_scrollbar`, which also makes the middle mouse button work, and `tiles_per_line` tells how many tiles fit |
| `views/`, `dialogs/` | Pages and dialogs. `views/game_options.rs` shows the options of the launcher and of single instances, `views/diagnosis.rs` what a log says about problems, `views/setup.rs` the setup that is shown until somebody signed in, `views/culprit.rs` the search for the mod behind one, `views/log/rows.rs` the lines and selected text of the log |
| `plates.rs`, `assets.rs`, `web_image.rs`, `theme_bridge.rs` | Voxel textures, embedded assets, pictures from the web, theme colors |
| `keys.rs` | Shortcuts and what users changed about them |
| `format.rs`, `file_choice.rs` | Times, sizes and counts as text, file dialogs |

Design rules live in [`docs/PLAN.md`](docs/PLAN.md) section 6. In short: no page or button without a working feature behind it, green only for Play and running games, all text from `locales/`.

### Looking at the UI without clicking yourself

The `driver` feature reads commands from stdin and can take screenshots. Point it at a scratch data directory, never at real user data. Only the setup is there without an account; `.github/try.py` shows the `accounts.json` that leads past it, which is enough for looking but not for playing:

```bash
cargo build -p xcvoxel-ui --features driver
printf 'wait 1500\nclick label:"Settings"\nwait 300\nscreenshot settings.png\nquit\n' |
  XCVOXEL_DATA_DIR=/tmp/xcv-test GPUI_KIT_DRIVER=stdin GPUI_KIT_DRIVER_SIZE=1280x820 path/to/xcvoxel
```
