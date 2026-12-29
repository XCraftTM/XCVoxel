# XCVoxel — Master Architecture & Implementation Plan

> **Status:** All phases are done, except for the open points in [section 8](#8-phased-implementation-roadmap)  
> **Project Name:** XCVoxel  
> **Author:** XCraftTM  
> **License:** GPL-3.0-only  
> **Target Platforms:** Windows (x64, ARM64), Linux (x64, ARM64 — X11 & Wayland), macOS (Apple Silicon & Intel)  
> **Language:** Rust (Edition 2024, Workspace Resolver 3)  

---

## 1. Vision & Core Goals

**XCVoxel** is a next-generation, open-source Minecraft: Java Edition launcher that fuses:

1. **Modrinth App's modern visual polish & effortless UX** — clean left icon rail, unified Play hub with Quick-Play, rich Discover & project detail views, built-in skin & cape management, and intuitive content toggling.
2. **Prism Launcher's performance, transparency & power-user depth** — instant startup, low idle RAM (~20–35 MB target), strict instance isolation, editable version component stacks (Minecraft, LWJGL, mod loaders, custom patches), worlds/servers/screenshots/logs managers, custom wrappers/commands, portable mode, and zero telemetry or ads.
3. **First-class modularity & External Store extensibility** — built-in stores (Modrinth, CurseForge, FTB, ATLauncher, Technic, GitHub Releases) use the *exact same* `StoreProvider` abstraction as external, self-hosted, or community plugin stores (including zero-code self-hosted HTTP registries and sandboxed third-party store plugins).
4. **Modern 2026 Minecraft readiness** — native support for Minecraft's year-based releases (**26.1–26.4+**), **Java 25** auto-provisioning, **Generational ZGC** presets, **Vulkan vs. OpenGL** graphics backend toggles per instance, and updated save layouts (`world/players/data/`).
5. **Signature XC Design System** — an **Aqua, Blue & Deep Black Dark Style** (midnight blue surfaces paired with crisp `#00D8F0` Aqua), plus modular `.toml` theme packs and selectable UI density (including Touch-friendly scaling).

---

## 2. Technology Stack & Architectural Trade-Offs

### 2.1 Core Principle: Headless Rust Engine First

Every piece of launcher logic — metadata resolution, authentication, downloads, Java provisioning, mod loader installation, store orchestration, plugin sandboxing, SQLite indexing, and game process supervision — lives in **UI-agnostic Rust library crates**. The UI crate is a thin reactive view layer on top of `xcvoxel_app::Launcher`, which has one method for everything the program can do. The command line and the MCP server use the same one.

This guarantees:
- **Testability:** Full end-to-end integration tests, CLI automation, and optional MCP server control work without spawning a GUI window.
- **Longevity:** The UI layer can evolve or even swap backends without rewriting launcher logic.
- **Performance:** All I/O, hashing, archive extraction, JSON/NBT parsing, and network concurrency happen in native compiled Rust on a `tokio` runtime.

### 2.2 UI Framework Comparison & Recommendation

| Criterion | **GPUI (`gpui` + `gpui-component`)** *(Recommended)* | **Tauri v2 (Rust + Svelte 5 / SolidJS / React)** | **Slint 1.19 (`wgpu` + Software)** | **Iced 0.14+** |
| :--- | :--- | :--- | :--- | :--- |
| **100% Pure Rust** | Yes (single Cargo workspace) | No (Cargo + Node/Vite/TS) | Yes (`.slint` DSL + Rust) | Yes |
| **Idle RAM** | **~20–35 MB** | ~55–120 MB (WebView2/WebKitGTK subprocesses) | **~15–30 MB** | ~20–35 MB |
| **Startup Latency** | **<100 ms** | ~250–500 ms | **<100 ms** | <120 ms |
| **Modrinth-Style Rich UI** | **Excellent** (Tailwind-like Rust builder API, `gpui-component` 60+ widgets, native Markdown, virtualized lists/tables, custom titlebar) | **Effortless** (full HTML/CSS/Tailwind/WebGL) | Moderate (rich Markdown, galleries & dynamic tables require custom work) | Moderate (more boilerplate for complex cards/popovers) |
| **100k+ Log Lines / 500+ Mods** | **120 FPS** (built-in virtualized lists & rope text engine) | Good (virtualized DOM required) | Good (model-backed ListView) | Good |
| **Real-World Launcher Proof** | **Pandora Launcher** (`Moulberry/PandoraLauncher`) | **Modrinth App** (`Theseus`) | — | Siglauncher |
| **Low-End / Legacy GPU Support** | DX11 / Vulkan / Metal (verify fallback on old GPUs) | System WebView (broad fallback, WebKitGTK Linux quirks) | Best (built-in CPU software renderer) | `wgpu` + `tiny-skia` software fallback |
| **3D Skin Preview** | Custom isometric/3D software-to-texture or `wgpu` canvas | Trivial (`skinview3d` WebGL) | Custom `wgpu` texture | Custom `wgpu` shader |
| **License Compatibility** | Apache-2.0 (GPLv3 compatible) | MIT/Apache-2.0 (GPLv3 compatible) | GPLv3 (matches project license) | MIT (GPLv3 compatible) |

#### Decision
- **Primary Recommendation:** **Pure Rust with `gpui` + `gpui-component`** (Longbridge). It achieves true Prism-class performance (~25 MB RAM, instant startup, 120 FPS scrolling across massive mod lists and logs) while offering a modern Tailwind-inspired styling ergonomics and 60+ polished UI components (`shadcn/ui` caliber) to nail Modrinth's look and feel — all inside a single Rust workspace.
- **Pragmatic Fallback:** **Tauri v2 + Svelte 5 (or React 19) + Tailwind CSS**, sharing the *exact same* headless Rust crates (`crates/xcvoxel-*`). If during Phase 0 prototyping GPUI exhibits unacceptable driver/GPU issues on older target hardware (e.g., legacy Linux GPUs without Vulkan 1.2) or slows down rich-media UI iteration, switching the presentation shell to Tauri v2 requires zero core-engine rewrites.

### 2.3 Core Rust Dependency Stack

| Concern | Crates |
| :--- | :--- |
| Async runtime | `tokio` |
| HTTP and TLS | `reqwest` with `rustls`, HTTP/2, gzip and brotli |
| Database | `rusqlite` with bundled SQLite |
| Formats | `serde`, `serde_json`, `toml`, `fastnbt` |
| Archives | `zip`, `tar`, `flate2` |
| Checksums and signatures | `sha1`, `sha2`, `md-5`, own Murmur2 for CurseForge, `ed25519-dalek` |
| Secrets | `keyring` |
| Plugins | `rquickjs` |
| Files | `directories`, `reflink-copy`, `tempfile`, `trash`, `junction` |
| Pictures | `image`, own software renderer for skins |
| Server status | own implementation of the Server List Ping, `hickory-resolver` for SRV records |
| Diagnostics | `tracing`, `thiserror` |
| Interface | `gpui-kit` (GPUI and gpui-component) |
| Translations | TOML tables in `locales/` |

---

## 3. High-Level System Architecture

```mermaid
flowchart TD
    UI["xcvoxel-ui (GPUI)"]
    CLI["xcvoxel-cli (command line and MCP server)"]
    APP["xcvoxel-app (Launcher)"]

    subgraph Core["Headless crates"]
        INST["xcvoxel-instance (content, worlds, servers, screenshots, logs)"]
        LAUNCH["xcvoxel-launch (preparing, starting, crash analysis)"]
        META["xcvoxel-meta (Minecraft and mod loaders)"]
        JAVA["xcvoxel-java (finding and installing Java)"]
        AUTH["xcvoxel-auth (accounts, skins, keyring)"]
        PACK["xcvoxel-pack (modpacks, import, export)"]
        STORE["xcvoxel-store (search, dependencies, updates)"]
        BUILTIN["xcvoxel-store-builtin (Modrinth, CurseForge, FTB, ATLauncher, Technic, GitHub, xcstore-v1)"]
        PLUG["xcvoxel-plugin (sandboxed QuickJS plugins)"]
        UPDATE["xcvoxel-update (signed releases)"]
        DB["xcvoxel-db (SQLite)"]
        NET["xcvoxel-net (downloads, cache, checksums)"]
    end

    UI --> APP
    CLI --> APP
    APP --> INST & LAUNCH & AUTH & PACK & BUILTIN & PLUG & UPDATE & DB
    LAUNCH --> META & JAVA & INST
    PACK --> STORE & INST
    BUILTIN --> STORE
    PLUG --> STORE
    STORE --> INST & NET
    META --> NET
    JAVA --> NET
    UPDATE --> NET
```

### 3.1 Cargo Workspace Layout

[`AGENTS.md`](../AGENTS.md) has the map of all crates and folders.

---

## 4. Deep-Dive: Modular Architecture & External Store System

Instead of hard-wiring Modrinth and CurseForge into views and downloads, everything that finds and installs content goes through one contract. These parts can be extended:

1. **Stores** (`StoreProvider`): search, details, versions, recognizing files, updates. Built-in stores, stores users add by address, and plugins all implement the same trait.
2. **Mod loaders** (`xcvoxel-meta/src/loaders`): one module per family turns the loader's metadata into the same launch profile.
3. **Pack formats** (`xcvoxel-pack/src/read`, `export.rs`): every format is read into the same plan.
4. **Reactions to games:** plugins of the kind `events` learn when games start and end.
5. **Themes and translations:** `.toml` files in the data folder or in plugins.

### 4.1 The `StoreProvider` Core Trait

Every store implements the same contract. Only the first four methods are required, the others have defaults that build on them:

```rust
#[async_trait]
pub trait StoreProvider: Send + Sync {
    fn info(&self) -> &StoreInfo;
    async fn search(&self, query: &SearchQuery) -> StoreResult<SearchPage>;
    async fn project(&self, id: &str) -> StoreResult<ProjectDetails>;
    async fn versions(&self, project_id: &str, content_type: ContentType, target: &Target)
        -> StoreResult<Vec<Version>>;

    async fn version(&self, project_id: &str, version_id: &str) -> StoreResult<Version>;
    async fn filters(&self, content_type: ContentType) -> StoreResult<Vec<FilterGroup>>;
    async fn changelog(&self, project_id: &str, version_id: &str)
        -> StoreResult<Option<FormattedText>>;
    async fn identify(&self, files: &[LocalFile]) -> StoreResult<HashMap<usize, Version>>;
    async fn versions_by_id(&self, ids: &[(String, String)])
        -> StoreResult<Vec<(ProjectSummary, Version)>>;
    async fn latest_for(&self, files: &[LocalFile], content_type: ContentType, target: &Target)
        -> StoreResult<HashMap<usize, Version>>;
    async fn modpack(&self, project_id: &str, version_id: &str) -> StoreResult<PackSource>;
}
```

- `StoreInfo` holds id, name, color, trust tier (built in, added by the user, plugin), content types and capabilities (`identify`, `batch_updates`, `lookup_by_slug`).
- A file is either `FileSource::Direct` with addresses and headers, or `FileSource::Manual` with the page where the user has to download it. That is how files work whose authors forbid other launchers to download them.

### 4.2 Three Tiers of External Store Integration

#### Tier 1: Built-in Native Rust Store Crates (Toggleable in Settings)

| Store | API / Protocol | Hashing / Identification | Special Handling |
| :--- | :--- | :--- | :--- |
| **Modrinth** | Labrinth REST v2 (`/v2/search`, `/v2/project`, `/v2/projects`, `/v2/version_files`, `/v2/version_files/update`) + v3 where needed | `sha512`, `sha1` | Descriptive `User-Agent`, strict 300 req/min token-bucket rate limiter, always prefer batch endpoints |
| **CurseForge** | Core API v1 (`api.curseforge.com/v1`, gameId `432`, classIds: Mods `6`, Resource Packs `12`, Worlds `17`, Modpacks `4471`, Shaders `6552`, Data Packs `6945`) | Murmur2 (seed `1`, bytes `0x09`, `0x0A`, `0x0D`, `0x20` stripped) via `/v1/fingerprints/432` | Requires `x-api-key` (entered by the user, kept in the Keyring); honors `allowModDistribution == false` / `downloadUrl == null` with a **Browser-Assist Queue** that opens URLs, watches the user's `Downloads` folder, verifies hash, and auto-imports! |
| **FTB** | `api.feed-the-beast.com/v1/modpacks/` | SHA-1 / file manifest | Public & private pack codes, custom `User-Agent`, delegates CF-hosted files cleanly |
| **ATLauncher** | `api.atlauncher.com/v1/` & GraphQL v2 | SHA-1 / MD5 | Pack catalog + optional mod selection dialog during install |
| **Technic / Solder** | `api.technicpack.net` + arbitrary self-hosted Solder URLs | MD5 / SHA-1 | Supports public, hidden (by slug), and token-protected private Solder packs |
| **GitHub Releases** | `api.github.com/repos/{owner}/{repo}/releases` | SHA-256 / asset match | Subscribe to any GitHub repo as a tracked external mod source with automatic update checks & optional GitHub PAT for higher rate limits |

#### Tier 2: Zero-Code External Stores (Paste URL → Instant Store!)

Users can add external or self-hosted stores directly in **Settings → Stores → Add External Store** without writing a single line of plugin code:

1. **Modrinth-Compatible Endpoint Mode** *(ideal for self-hosted Labrinth-compatible platforms)*:
   - Point XCVoxel at any base URL implementing Modrinth's `/v2/search`, `/v2/project/{id}`, `/v2/project/{id}/version`, and `/v2/version_files` contract.
   - Optional access token, stored exclusively in the OS keyring.
2. **XCVoxel Open Store Protocol (`xcstore-v1`)**:
   - A clean, lightweight, open JSON specification designed so a friend group, server network, or static web host (GitHub Pages, Nginx, S3, or any self-hosted registry) can publish a full mod/modpack store in minutes — completely generic with zero private service references baked into XCVoxel.
   - A manifest at `https://<host>/xcstore.json` describes the store. The full format is in [`specs/xcstore-v1.md`](specs/xcstore-v1.md).
   - **Static:** a single `catalog.json`, searched in the launcher. Fits a static file server with zero maintenance.
   - **Dynamic:** a small REST API for search, projects, versions, checksums and updates.
   - **Security Guardrails:** HTTPS mandatory (HTTP allowed only for `localhost` / `127.0.0.1` / explicit LAN opt-in); every downloadable artifact must provide a `sha256` or `sha512` checksum; optional Ed25519 signature verification on manifests.

#### Tier 3: Sandboxed External Store & Feature Plugins (`.xcvplugin`)

For third-party stores with completely custom APIs, scraping/pagination quirks, custom auth flows, or launcher feature extensions:

- A folder or `.xcvplugin` archive with `plugin.toml` and `index.js`. The format and the functions are in [`specs/plugin-api.md`](specs/plugin-api.md), types in `sdk/`, two examples in `plugins/`.
- Runs in **QuickJS** with 64 MB of memory and 10 seconds per call, without access to files, processes or the network.
- Requests go through Rust, which only lets them reach the hosts named in `plugin.toml`, only with HTTPS, and with rate limits. Secrets are filled in there, so the plugin never sees them.
- Plugins return metadata and addresses. Downloading and checking files is up to Rust.
- Users see the hosts and secrets before a plugin runs for the first time, and again when an update wants more.

### 4.3 Cross-Store Intelligence (Unified Search, Dependency Resolution & Updates)

1. **Unified Multi-Store Search:** Discover can target a single store (full store-native facets) OR **"All Enabled Stores"** (concurrent fan-out query with per-store timeouts, merged ranking, store badge chips, and visual grouping when the same mod exists on both Modrinth and CurseForge!).
2. **Smart Cross-Store Dependency Resolver:**
   - When installing a mod from Store A (e.g., a custom self-hosted store or CurseForge), XCVoxel inspects both store-declared dependencies AND embedded JAR metadata (`fabric.mod.json`, `quilt.mod.json`, `META-INF/neoforge.mods.toml`, `META-INF/mods.toml`).
   - Resolves missing dependencies first in the originating store, then falls back to enabled priority stores (user-configurable store priority order, e.g., `Custom Store → Modrinth → CurseForge`) by matching canonical mod IDs / slugs.
3. **Packwiz-Compatible Local Tracking:**
   - Every file from a store gets a small `.xcv.toml` in the instance's `.index/`, see [`specs/instance-format.md`](specs/instance-format.md).
   - Even manually dropped JARs (without sidecars) are automatically identified on demand via batch hash lookup across all hash-capable enabled stores!

---

## 5. Minecraft Engine, Launch Pipeline & 2026 Compatibility

### 5.1 Metadata Resolution (Resilient Dual-Source Architecture)

Rather than depending blindly on a single third-party metadata mirror, `xcvoxel-meta` uses a **Direct-First + Prism Meta Fallback** strategy:

| Component | Primary Upstream Source | Secondary / Legacy Source |
| :--- | :--- | :--- |
| Vanilla Minecraft | Mojang Piston Meta v2 (`piston-meta.mojang.com/mc/game/version_manifest_v2.json`) | `meta.prismlauncher.org/v1/net.minecraft/` |
| Fabric | `meta.fabricmc.net/v2/versions/` | `meta.prismlauncher.org/v1/net.fabricmc.fabric-loader/` |
| Quilt | `meta.quiltmc.org/v3/versions/` | `meta.prismlauncher.org/v1/org.quiltmc.quilt-loader/` |
| NeoForge | `maven.neoforged.net/api/maven/versions/releases/net/neoforged/neoforge` + installer JAR | `meta.prismlauncher.org/v1/net.neoforged/` |
| Forge | `files.minecraftforge.net` / Forge Maven + installer JAR | `meta.prismlauncher.org/v1/net.minecraftforge/` |
| LWJGL Overrides | `meta.prismlauncher.org/v1/org.lwjgl3/` & `org.lwjgl/` | Local custom JSON component patches |
| Legacy Loaders (LiteLoader, Cleanroom, Babric, Legacy Fabric, Ornithe) | Respective upstream meta APIs | `meta.prismlauncher.org/v1/` |

All metadata responses are cached locally in SQLite + JSON cache with `ETag` / `Last-Modified` validation, enabling **full offline launching** once an instance has been prepared!

**Components.** A game is put together from LWJGL, Minecraft, a mod loader and what users add, in this order. Users can add JSON components in Prism's format, Java agents, JARs that belong inside Minecraft's own, and one that replaces it. The launcher looks into a file to find out which of these it is. Every published part can be copied into the instance and changed there (`xcvoxel-app/src/components.rs`).

**OptiFine** may only be downloaded by users themselves. They choose the file, and the launcher does what OptiFine's installer would do: a component without a loader, a mod with Forge, and a JAR inside Minecraft's for very old versions (`optifine.rs`).

### 5.2 Modern Forge & NeoForge Installer Processor Pipeline

Modern Forge (1.13+) and NeoForge do not ship a pre-patched client JAR; they distribute an installer JAR containing `install_profile.json`, `version.json`, and `data/client.lzma`.

XCVoxel implements a native Rust **Processor Pipeline**:
1. Download installer JAR into CAS cache and extract `install_profile.json`, `version.json`, and `data/` entries.
2. Download all Maven libraries referenced in `install_profile.json` and `version.json` concurrently (verifying SHA-1 hashes).
3. Resolve the `data` substitution map (`{MINECRAFT_JAR}`, `{SIDE}`, `{ROOT}`, `{INSTALLER}`, `[group:artifact:version:classifier@ext]` Maven coordinates, and `'literal'` strings).
4. Filter `processors` where `sides` is omitted or contains `"client"`.
5. For each processor:
   - Check `outputs` SHA-1 cache first — **skip execution if valid patched outputs already exist in the global cache!**
   - Resolve processor JAR's `Main-Class` from its `META-INF/MANIFEST.MF`.
   - Spawn the resolved Java runtime (`tokio::process::Command`) with `-cp <processor_jar + classpath>` and substituted arguments, streaming progress to the task UI.
   - Verify every declared output file's SHA-1 hash; fail cleanly with full diagnostic output on mismatch.
6. Merge `version.json` onto the vanilla component (libraries, `mainClass`, `arguments.jvm` including `-p` / `--add-modules` / `--add-opens` / `-DignoreList=...`, and `arguments.game`).

### 5.3 Minecraft 26.x (2026) First-Class Support

Minecraft's 2026 releases (`26.1`, `26.2`, `26.3`, `26.4+`) introduced major technical shifts that XCVoxel supports natively from Day 1:

1. **Year-Based Version Sorting & Parsing:** Custom `McVersion` parser that cleanly understands legacy releases (`1.21.11`, `1.7.10`), snapshots (`25w45a`), pre-releases/RCs, AND year-based versions (`26.1`, `26.4-rc1`, `26.4-snapshot-2`) without mis-sorting `26.4` against `1.21.x`.
2. **Java 25 Auto-Provisioning:** Reads `javaVersion.majorVersion` from Piston Meta (class file version `69.0` → Java 25 for 26.1+, Java 21 for 1.20.5–1.21.x, Java 17 for 1.18–1.20.4, Java 8 for ≤1.16.5). Automatically fetches matching OpenJDK 25 / 21 / 17 / 8 runtimes via Mojang's runtime manifest or Adoptium API v3.
3. **Vulkan / OpenGL Graphics Backend Controls:**
   - Minecraft 26.4 defaults to **Vulkan** (Vibrant Visuals pipeline), while certain GPU drivers (including specific NVIDIA/older AMD drivers) can hit `VK_ERROR_DEVICE_LOST` on window resize.
   - Every instance can leave the choice to the game, or use Vulkan or OpenGL. After a crash of the Vulkan driver (`VK_ERROR_DEVICE_LOST`), one click switches to OpenGL and starts again.
4. **Updated Memory & GC Defaults:**
   - Defaults to **4 GB `-Xmx`**, which can be changed for all or single instances.
   - Ships curated, selectable **JVM Flag Presets**:
     - *Modern Low-Latency (Generational ZGC)*: `-XX:+UseZGC -XX:+ZGenerational` (Java 21/25+)
     - *Balanced (G1GC Tuned)*: clean client-focused G1GC pause target flags
     - *Minimal / Low-RAM (4 GB System Mode)*: compact heap + Serial/G1 tuning for older laptops
     - *Custom*: raw editable flag list
5. **Updated World Save Paths:** Worlds & player-data inspector supports both legacy `saves/<world>/playerdata/<uuid>.dat` and Minecraft 26.x `saves/<world>/players/data/<uuid>.dat`.
6. **Quick Play Support:** Native `--quickPlaySingleplayer "<folder>"`, `--quickPlayMultiplayer "<host:port>"`, and `--quickPlayRealms "<id>"` launching directly from Home cards, Worlds tab, and Servers tab!

**Options.** Java, memory, arguments, window, log, commands, environment, tweaks and Linux are groups of options. The launcher has values for all of them. An instance follows it, group by group, until the user gives it values of its own (`xcvoxel-core/src/options.rs`). The same view shows both.

**Without the internet.** `xcvoxel-net` tells a missing connection from a server that is down, and looks for it again. The interface shows it in the title bar and marks every action that needs the internet. What was loaded before starts anyway, also with a Microsoft account whose sign-in has run out.

### 5.4 Authentication Architecture & Azure Client ID Strategy

```mermaid
sequenceDiagram
    participant User
    participant XCVoxel as XCVoxel (xcvoxel-auth)
    participant Browser as System Browser / Device Flow
    participant MSA as Microsoft Entra (/consumers)
    participant XBL as Xbox Live & XSTS
    participant MC as api.minecraftservices.com
    participant Vault as OS Keyring

    User->>XCVoxel: Click "Add Microsoft Account"
    XCVoxel->>Browser: Open the page and show a code (device code flow)
    Browser->>MSA: User signs in (scope: XboxLive.signin offline_access)
    MSA-->>XCVoxel: Access Token + Refresh Token
    XCVoxel->>Vault: Store Refresh Token (encrypted by OS)
    XCVoxel->>XBL: POST /user/authenticate (RpsTicket: d=<access_token>)
    XBL-->>XCVoxel: XBL Token + User Hash (uhs)
    XCVoxel->>XBL: POST xsts.auth.xboxlive.com/xsts/authorize (RelyingParty: rp://api.minecraftservices.com/)
    XBL-->>XCVoxel: XSTS Token (handle error codes: 2148916233 no Xbox, 2148916238 child account)
    XCVoxel->>MC: POST /authentication/login_with_xbox ("XBL3.0 x=<uhs>;<xsts>")
    MC-->>XCVoxel: Minecraft Bearer Token (24h TTL)
    XCVoxel->>MC: GET /entitlements/license + GET /minecraft/profile
    MC-->>XCVoxel: Ownership verified + UUID, Username, Skins, Capes
```

> [!IMPORTANT]
> **Mojang approval** ([`aka.ms/mce-reviewappid`](https://aka.ms/mce-reviewappid))
> XCVoxel has its own registration at Microsoft Entra, approved by Mojang, and its client id is part of the source code, as it is not a secret.
> - Forks have to register their own app, have it approved by Mojang, and set `XCVOXEL_MSA_CLIENT_ID` at compile time.
> - Client ids of other launchers are never used.
> - The rules of that review: the game has to be owned and the player signed in before anything starts, whatever the server allows. Therefore there are no offline accounts, and none will be added. Without the internet, the last sign-in counts.

### 5.5 Content-Addressable Storage (CAS) & Deduplication

The layout of the data folder and of an instance is described in [`specs/instance-format.md`](specs/instance-format.md). Downloads with a known checksum are stored once under `cache/blobs/`, named by their checksum.

- **Hardlink / CoW Reflink Optimization:** When installing a mod or cloning an instance, files that never change (`.jar`, `.zip` packs) are linked from `cache/blobs/`, as reflinks on Btrfs, XFS and APFS and as hard links elsewhere, or copied if the drive can do neither. Mutable files (`config/`, `options.txt`, `saves/`) are always copied cleanly.

---

## 6. UI/UX & Aqua-Blue-Black Design System

### 6.1 Visual Identity: XC Midnight Aqua

A desktop program, not a website: a dark window frame holds one lighter page, surfaces step up in visible blue-tinted levels, and color is reserved for meaning.

| Token | Midnight Aqua | Role |
| :--- | :--- | :--- |
| `bg_void` | `#0A111A` | Window frame: title bar and left rail |
| `bg_base` | `#111B29` | Page canvas |
| `bg_surface` | `#192638` | Cards, setting groups, "continue playing" panel |
| `bg_elevated` | `#213248` | Hovered rows, menus, buttons |
| `bg_input` | `#2A3E58` | Selected segment, hovered buttons |
| `border_subtle` / `default` / `strong` | `#9CC8E8` at 8 / 14 / 28 % | Lines between rows, menu and input borders, hovered borders |
| `accent_aqua` | `#00D8F0` | Primary action, selection, focus ring, drop markers |
| `accent_aqua_soft` | `#00D8F024` | Background of the selected rail or list entry |
| `status_play` | `#2EE67A` | **Only** Play and running games |
| `status_warn` / `status_danger` | `#F0B44C` / `#F2647E` | Log warnings, snapshots / stop, delete, crash |
| `text_primary` / `secondary` / `muted` | `#E9F2FA` / `#A9BBCD` / `#8A9FB4` | Titles / descriptions / timestamps and hints |

`xcvoxel-core` tests every bundled theme for a text contrast of at least 4.5 : 1 on its surfaces.

**Bundled Themes (all editable via `.toml`):**
1. **XC Midnight Aqua** *(Default)* — midnight blue surfaces.
2. **XC Abyss OLED** — `#000000` frame, near-black page.
3. **XC Graphite Aqua** — neutral dark gray surfaces.
4. **Custom Colors & User Themes** — Users can pick a custom accent color, tint surfaces to match the accent, choose a custom dark or light background color (with automatic contrast-checked text and borders), or save and manage custom `.toml` themes in `themes/`.

**Icons and backgrounds:** icons are the game's own items and blocks, drawn from the user's copy of Minecraft (`xcvoxel-app/src/game_pictures.rs`), or any picture of the user. Nothing of the game is part of the repository. Every icon sits on a small field of blocks in its own color, generated at runtime (`xcvoxel-ui/src/plates.rs`). The wide variant dissolves towards the left behind the "continue playing" panel and the instance header. Users can change both for each instance: another color, a texture of the game, an own picture, or nothing. This is the one decorative element; everything else stays plain.

**Typography & Density:**
- **UI Font:** `Inter` (Regular + SemiBold, bundled). **Monospace Font:** `JetBrains Mono` for logs.
- **Interface size:** `Compact` (90 %), `Default` and `Touch` (115 %) scale every length, not only the text.

### 6.2 Application Layout & Navigation Map

```text
┌──────────────────────────────────────────────────────────────────────────┐
│ [XC]  ← →  Instance › Mods › Discover    (● Preparing 1.8.8)      ─ □ × │
├────┬─────────────────────────────────────────────────────────────────────┤
│ ▦  │ ╭─────────────────────────────────────────────────────────────────╮ │
│ ◎  │ │ [icon]  Last played instance              ▪ ▪▪ ▪▪▪▪▪   [▶ Play] │ │
│ 👕 │ ╰─────────────────────────────────────────────────────────────────╯ │
│ P1 │ Library  [ Search instances ]                 [≡] [+▭] [+ New …]   │
│ P2 │ ▾ Games 2                                                           │
│    │   [tile] [tile]                                                     │
│ ⬇  │ ▾ Normal Versions 8                                                 │
│ ⚙  │   [tile] [tile] [tile] [tile] [tile]                                │
│ 🧑 │                                                                     │
└────┴─────────────────────────────────────────────────────────────────────┘
```

- **Rail:** Library, Discover, Skins, pinned instances, Downloads, Settings, account menu. Downloads is not a page: the ring around its icon shows the progress, and a click opens the list next to it.
- **Title bar:** Back and Forward like in a browser, also with the side buttons of the mouse, and the way to the page. Pills only appear while a game runs, when a new version is there, or without the internet.
- **Library:** panel for the last played instance, then categories as tiles or rows.
- **Menus:** what is behind three dots also opens with a right click anywhere on the element. Both come from one `Menu` (`components.rs`), so they cannot differ.
- **Moving things:** an entry follows the pointer and the others glide aside at once. Instances, categories, stores, servers, components and the cards of projects all use `reorder.rs`.
- **Selecting instances:** `Ctrl` or `Shift` with a click, or the box on a tile. A bar at the bottom and the right click then work on all of them.
- **Lists to choose from** (results in Discover, content of an instance, the look at an installation): a click anywhere on an entry marks it, its name or `Details` leads to its page. The arrow keys move, Space and Enter mark, Up and Down also lead from and to the search field, and Tab only stops at the buttons of the current entry (`list_keys.rs`).
- **Mouse wheel** (`smooth_scroll.rs`): each step is spread over the next frames, for everything in the window that scrolls. Touchpads, which are smooth already, are left alone.
- **Icons of stores** come from the websites of the stores (`icon_url`). They are trademarks, and Modrinth does not allow to pass its logo on, so none is part of the repository or the packages.
- **Middle mouse button:** scrolls whatever is under it, faster with the distance, like in browsers (`middle_scroll.rs`), and still opens links. Lists with their own scroll handle need `list_scrollbar` for that.
- **Pictures** (screenshots, galleries, skins) always have the same size. The width of the window decides how many are next to each other. Tiles of the library and cards in Discover may also get a little wider to fill the line.
- **Mouse cursor:** a pointing hand on everything that reacts to a click, menus included, and the arrow on what is turned off. What the library draws itself keeps the arrow, such as entries that open another menu and the X of dialogs.
- **Times:** texts like "3 h ago" show the exact date and time under the mouse (`exact_time` and `time_ago` in `components.rs`), in the user's time zone.
- **Discover:** kinds of content as tabs, one search over all stores or a single one, a panel with filters that can also leave things out, sorting in both directions, and pages. Several projects can be picked and installed together after a look at everything that comes along.
- **Project page:** description, versions and pictures, and cards with facts next to them, among them numbers from GitHub or Codeberg and the security check of Modgrade. Users choose the cards and their order.
- **Instance page:** `Overview` (worlds, folders, screenshots, modpack), `Content`, `Worlds` (with servers), `Screenshots`, `Log` (as text or as a diagnosis), `Settings` (general, version, game, Java, advanced).
- **Playtime page:** opens from the total time in the library, with bars for each day or month and the instances that were played.
- **Diagnosis of a log:** opens by itself after a crash. What helps is right there: the fix, a switch and the version from before for each suspicious mod, and the search for the mod behind a problem. A click on a message leads to its line in the text.
- **Loading** (`skeleton.rs`): lists and pages show the outline of what is about to appear, in its shape. It only comes after a moment, because most things are there before. What stores said the last time is shown at once, no matter how old it is, and replaced quietly when they answer (`backend::ask`). The page of a project already loads while the mouse rests on it.
- **Movement** (`motion.rs`): short, at most 0.45 seconds, and it shows where something comes from. New pages come from the right and the way back from the left, highlights glide to the selected entry, tiles appear one after the other. Nothing moves while nothing happens, because the launcher often stays open next to a game. The setting has three levels: all, only fading, none.
- **Setup:** language, theme and sign-in, one after the other, in place of the whole launcher. It comes back when nobody is signed in any more. Links and files that were opened meanwhile wait for its end.
- **Settings:** Appearance, Shortcuts, Game, Java, Advanced, Stores, Plugins, AI & command line, Storage, Accounts, About.
- **Palette** (`Ctrl+K`): play, open or change anything by typing.
- **Messages** appear at the bottom right, never on top of the Play button.
- **Shortcuts to games** hand `--launch` to the launcher, optionally with `--world` or `--server`. A launcher that was only opened for that shows how far the start is, steps aside when the game shows its window, and ends with it.

**Rules for new UI:** no page or button without a working feature behind it. Status and metadata appear where they matter instead of in permanent side panels or status bars. All text comes from `locales/`.

---

## 7. Security, Privacy & Reliability Engineering

1. **Zero Telemetry & Zero Ads:** No analytics, no tracking beacons, no sponsored placements. Outbound requests only go to Mojang, the mod loaders, Java, the enabled stores, and, for the cards of a project page, to GitHub, Codeberg and Modgrade. Hidden cards ask nobody.
2. **OS Keyring Secret Isolation:** Microsoft OAuth refresh tokens, Minecraft access tokens, CurseForge API keys, GitHub PATs, and external store tokens are stored exclusively via OS credential vaults (`keyring`) — never written in plaintext to `config.toml` or `xcvoxel.db`.
3. **Mandatory Integrity Verification:** Every downloaded JAR, Minecraft asset, Java runtime archive, and store artifact is verified against SHA-512 / SHA-256 / SHA-1 before being committed into the CAS blob store or instance folder.
4. **Path Traversal Defense:** Every path from an archive, a pack or a store goes through `safe_join`, which refuses `..` and absolute paths. Symbolic links are never unpacked, and packs can only add patches, JAR mods and libraries next to the game folder, never the launcher's own files.
5. **Log Scrubbing:** Both live export and `mclo.gs` uploads automatically redact access tokens, session IDs, user home paths, and local IPs before transmission.
6. **Nothing Half Done:** Settings and archives are written to a temporary file and renamed; SQLite runs in WAL mode. Installations wait in a staging folder until everything has arrived, and what a cancelled one or a power failure leaves behind is deleted.
7. **Plugin Capability Containment:** Plugins cannot touch the filesystem, spawn processes, or contact hosts outside their declared `permissions.net_hosts`.
8. **Signed Updates:** The launcher only installs new versions of itself whose description is signed with the key of the project, and whose files match its checksums.

---

## 8. Phased Implementation Roadmap

Each phase produces a runnable, tested vertical slice with explicit exit criteria.

### Phase 0 — Foundation, Tooling & UI Prototype (Milestone: Bootable Aqua Shell) — **Completed**
**Goal:** Establish the Cargo workspace, engineering standards, Aqua theme tokens, and validate the GPUI UI stack on Windows & Linux.
- [x] Initialize Git repository, GPL-3.0 `LICENSE`, `README.md`, `AGENTS.md`, `rustfmt.toml`, `.gitignore`, and Cargo workspace (`edition = "2024"`, `resolver = "3"`).
- [x] Create `xcvoxel-core` (paths, Portable Mode detection, `McVersion` 26.x + legacy parser/sorter, typed error hierarchy, config schema).
- [x] Create `xcvoxel-db` (SQLite connection pool, WAL mode, initial migration schema for instances, cache, stores, playtime).
- [x] Create `xcvoxel-ui` minimal prototype using `gpui-kit` (`gpui` + `gpui-component`):
  - Custom frameless titlebar, left icon rail, Play library grid/list, Discover preview, Stores & Plugins view, and live Settings.
  - Load `themes/midnight-aqua.toml`, `abyss-oled.toml`, `graphite-aqua.toml` and `locales/en.toml`, `de.toml`.
  - **Validation Gate:** Passed on Windows (Direct3D 11.1 on RTX 4070 Super, core init 18 ms, full window open ~380 ms in debug build, zero asset/runtime errors). Linux CI matrix configured.
- [x] Set up GitHub Actions CI (`cargo fmt --check`, `cargo clippy -- -D warnings`, `cargo test`).

### Phase 1 — Core Minecraft Engine: Meta, Java, Auth & Vanilla Launch (Milestone: Play Vanilla 1.21.x & 26.4) — **Completed**
**Goal:** Launch real Vanilla Minecraft instances cleanly with automatic Java provisioning and full Microsoft authentication.
- [x] **`xcvoxel-net`:** Concurrent HTTP/2 download engine with progress events, retries with exponential backoff, per-host token-bucket rate limiter, SHA-1/SHA-256/SHA-512/MD5 verification, SQLite ETag/TTL offline cache, and CAS blob store with reflink/hardlink support.
- [x] **`xcvoxel-java`:** Cross-platform JVM discovery (`PATH`, `JAVA_HOME`, Windows/Linux/macOS standard paths, Mojang runtime dirs), fast `release` + `java -version` probing, and auto-download from Mojang Piston Runtime & Eclipse Adoptium API v3 (**Java 8, 17, 21, 25**).
- [x] **`xcvoxel-meta`:** Mojang Piston Meta v2 parser (version manifest, client JAR, asset index, OS/arch/feature library & argument rules, natives handling) + offline cache with ETags and SHA-1 checks.
- [x] **`xcvoxel-auth`:** Microsoft OAuth2 Device Code → XBL → XSTS → Minecraft Services → Profile flow with OS Keyring secret storage (`keyring`, zero plaintext tokens), silent refresh and the check that the account owns the game.
- [x] **`xcvoxel-launch`:** Isolated instance preparation, full launch argument builder, JVM flag presets (Generational ZGC for Java 21/25, G1GC, Low-RAM), **MC 26.x Vulkan/OpenGL `options.txt` graphics toggle**, Quick Play flags, safe path-traversal-guarded natives extraction, live stdout/stderr streaming, crash hint detection (including `VK_ERROR_DEVICE_LOST` -> 1-click OpenGL fallback), playtime recording, and Force Kill.
- [x] **UI Wiring:** Accounts manager (Microsoft Device Code), Java runtimes & RAM settings, live Mojang version creator, Downloads progress queue, Play hub launch/kill/running state, and live Console/Logs view.
- [x] **Exit Criteria:** Verified live against Mojang Piston Meta v2 (`26.4.1` Java 25 & `1.21.11` Java 21) and cold end-to-end download + boot + live log capture + Force Kill of real Vanilla Minecraft **26.4.1**.

### Phase 2 — Mod Loaders & Components — **Completed**
- [x] Fabric, Quilt, NeoForge, Forge (old and new), LiteLoader, Cleanroom, Legacy Fabric, Babric and Ornithe, from their own servers with Prism's metadata as a second source.
- [x] Installers of Forge and NeoForge run natively, with cached results.
- [x] Change Minecraft, loader and LWJGL of an existing instance, add, sort, change and switch off components: JSON in Prism's format, JAR mods, a Minecraft of its own, Java agents, LiteLoader next to Forge, and OptiFine.
- [x] Names, versions, icons, authors and dependencies of mods are read from their files.
- [x] **Exit criteria:** `live_launch.rs` starts real games with every loader, from Beta 1.7.3 to 26.4.1.

### Phase 3 — Stores, Modrinth & CurseForge — **Completed**
- [x] `StoreProvider`, registry, combined search, order of stores, dependencies across stores, updates in batches, content index in packwiz' format.
- [x] Modrinth and CurseForge, including files that have to be downloaded in the browser.
- [x] Discover, project pages, and the content of instances with filters, updates, pinned versions, problems with mods, and files by drag and drop.
- [x] A key for CurseForge can be built in, or users enter their own.

### Phase 4 — External Stores & Plugins — **Completed**
- [x] `xcstore-v1`, static and dynamic, with optional signatures, and servers with Modrinth's API.
- [x] FTB, ATLauncher, Technic and Solder, GitHub Releases.
- [x] Sandboxed plugins for stores, events, themes and translations, types in `sdk/` and two examples in `plugins/`.
- [x] Adding stores by address, installing plugins with a look at their permissions, plugin settings.

### Phase 5 — Worlds, Servers, Screenshots, Diagnostics & Packs — **Completed**
- [x] Read `.mrpack`, CurseForge, Prism and MultiMC, packwiz and `.xcvpack`; install packs of FTB, ATLauncher and Technic; export `.mrpack`, CurseForge (with Murmur2 fingerprint matching), `.xcvpack`, Prism and packwiz.
- [x] Copy instances from Prism Launcher, MultiMC, the Modrinth App, the CurseForge App and Mojang's launcher.
- [x] Worlds (details, backup, copy, rename, delete, data packs), servers (status, editing, joining), screenshots (viewer, copy, save, rename, delete).
- [x] Crash analysis with fixes, logs shared on mclo.gs without private details.
- [x] Commands around the game, environment, GameMode, MangoHud, dedicated graphics card and Wayland on Linux, sync groups.
- [x] Skins and capes with a 3D preview and a collection.

### Phase 6 — Polish & Distribution — **Completed, except for the open points**
- [x] Palette (`Ctrl+K`), three sizes, themes, screen reader labels and full keyboard use.
- [x] Command line and MCP server (`xcvoxel-cli mcp`).
- [x] The newest build of a mod project is copied into an instance before each start.
- [x] Closing the window keeps running games alive, a second start hands its request to the first one, and links and pack files open in the launcher.
- [x] Signed updates from inside the launcher with Stable and Nightly channels, seamless background download, and one-click restart. Installer and portable version for Windows, AppImage, `.deb` and `.rpm` for Linux, universal `.dmg` for macOS, built by [`release.yml`](../.github/workflows/release.yml) and [`nightly.yml`](../.github/workflows/nightly.yml).
- [x] Tests with fake servers for downloads, stores, plugins and updates, and for archives that try to break out. Measured results are [below](#measured).

### Phase 7 — First Feedback — **Completed**
- [x] Way to the page in the title bar, Back and Forward, side buttons of the mouse.
- [x] Descriptions of projects look like on their websites (Markdown and HTML).
- [x] Discover with pages, more filters, both directions, and several projects at once.
- [x] Cards with facts on project pages, which users can sort and hide.
- [x] Icons and backgrounds from the game, for each instance.
- [x] Entries really move while they are dragged.
- [x] All options of Prism for the launcher and each instance, and Java for each range of Minecraft versions.
- [x] Page with the components of an instance.
- [x] Hints when something needs the internet.
- [x] Whole entries to click on, arrow keys in lists, and a pointing hand on everything clickable.
- [x] Names and versions of files from other launchers are looked up, so updates always show from which version to which.
- [x] Minecraft versions a pack is made for, from its formats (`pack_format.rs` lists them for each release and asks the game about newer ones).
- [x] How long games have been running, and exact times under the mouse.
- [x] Logs that scroll sideways or break long lines.
- [x] Groups, filters and sorting for screenshots.
- [x] The menu behind three dots also with a right click.
- [x] Shortcuts that start an instance, a world or a server, with the icon of the instance. Those on the desktop and in the Start menu go when the instance is deleted.
- [x] Deleting works while a file manager shows the folder, says so if a file is really in use, and asks before files are gone for good on a drive without a recycle bin.
- [x] As many pictures in a line as fit, instead of larger ones.
- [x] Scrolling with the middle mouse button.
- [x] Back to the version from before an update, for one or several mods and packs.
- [x] Search for the mod behind a problem, by halves and with dependencies in mind.
- [x] Playtime of the last 7 days, 30 days and 12 months.
- [x] Several instances selected at once, and shortcuts that can be changed.
- [x] Formats of packs for Minecraft versions that are newer than the launcher, read from the game's own file.
- [x] Shortcuts to games on macOS, as small programs in `~/Applications` or on the desktop.
- [x] Flatpak, and packages for ARM. Versions of Minecraft without files for ARM run translated on macOS and Windows, on Linux they get files from Prism's metadata.
- [x] AI assistants connected with a switch in the settings, and the command line known to all terminals.
- [x] Used on Ubuntu with GNOME, with games of every mod loader, and on macOS, Linux and Windows on ARM (`.github/workflows/try.yml`).
- [x] Diagnosis of logs and crash reports, also those of Java itself: cause, suspicious mods with reasons, changes since the last good game, messages in groups.
- [x] Browser OAuth2 PKCE login (`localhost` callback alongside Device Code/QR), HTTP/SOCKS5 proxy settings (with OS Keyring password and optional Minecraft JVM flags), per-instance account override, selective instance duplication, instance repair & modpack unlink, per-instance storage breakdown, library/content sorting & filtering, mod update channels & store release-type filter, mod list export (Markdown/HTML/Text/CSV), full drag-and-drop (modpacks, plugins, unzipped folders, cross-tab instance drops), world extras (copy to instance, reset world/dimensions, managed backups with 1-click restore), log regex search / auto-scroll / line limit, skin import by username/URL with optional animated 3D preview, global screenshot gallery with direct upload (Custom HTTP/ShareX, ImgBB, Imgur), and configurable system tray icon (`tray-icon` / pure-Rust `ksni` on Linux).

### Open
- [x] Approval of the client id by Mojang. Microsoft sign-in works end-to-end and the temporary `waits_for_approval` setup bypass has been removed.
- [ ] Games on a real Mac. The launcher was used on macOS, and games start there up to their window, but GitHub's computers have no graphics card for more.

### Measured

Release build on Windows 11 with a Ryzen 7 9800X3D and a GeForce RTX 4070 SUPER, December 2026. A computer that is three times slower still stays below the 16 ms of a screen with 60 pictures per second.

| | |
| :--- | :--- |
| Window visible after the start | 0.29 s, of which 5 ms are the launcher's own work |
| Memory with an empty library, 1 instance, 100 instances | 20 MB, 25 MB, 33 MB |
| Drawing all 2351 pictures of the game for the choice of an icon | 0.11 s |
| Scrolling through 500 mods | 4.5 ms of processor time per frame |
| Scrolling through a log with 100,000 lines | 2.6 ms per frame |
| Scrolling through 100 instances as tiles | 5.6 ms per frame |

---

## 9. Risk Register & Engineering Mitigations

| Risk | Impact | Mitigation |
| :--- | :--- | :--- |
| **Mojang Azure Client ID approval delay (`403 Invalid app registration`)** | Blocks out-of-the-box Microsoft login for public users until approved | Request the review as soon as the repository is public; follow the rules of the review form (no way to play without owning the game); support other client ids at build time |
| **CurseForge `allowModDistribution: false` & API Key ToS** | Certain popular CF mods cannot be downloaded directly via API | Comply strictly with CurseForge ToS; build a smooth Browser-Assist Queue watching the Downloads folder with automatic Murmur2 hash verification; support user-supplied API keys |
| **GPUI pre-1.0 API churn or legacy GPU compatibility (e.g. old AMD HD 5000)** | Build breakages or inability to run on very old hardware | Pin exact `gpui` / `gpui-component` revisions; keep UI strictly thin over headless Rust crates; test early in Phase 0 on Windows & Linux and retain Tauri v2 as a zero-engine-rewrite contingency |
| **Minecraft 26.x Vulkan driver crashes (`VK_ERROR_DEVICE_LOST`)** | Game crashes on window resize on affected GPU drivers | Provide first-class per-instance Vulkan/OpenGL override in Launch Settings + automatic Crash Analyzer detection with one-click OpenGL retry |
| **Forge / NeoForge installer format drift across MC versions** | Loader installation breaks on new Minecraft drops | Keep `LoaderProvider` modular with both upstream installer processor execution and `meta.prismlauncher.org` fallback; cover real installer fixtures in CI |
| **Malicious or buggy third-party store plugins** | Security risk or launcher crashes | Enforce strict capability sandboxing (`net_hosts` allowlist, zero FS/process access, Rust-side hash verification, QuickJS memory/time limits, explicit user permission prompt) |
| **Modrinth 300 req/min rate limit** | HTTP 429 failures when checking large modpacks | Always use batch endpoints (`/v2/projects`, `/v2/version_files`, `/v2/version_files/update`), SQLite metadata caching with TTL/ETags, and a per-host token-bucket limiter in `xcvoxel-net` |

---

## 10. Confirmed Architecture Decisions

Decided at the start:

1. **UI Stack:** **Pure Rust with `gpui` + `gpui-component`** (with a Phase 0 validation gate covering startup speed, idle RAM, HiDPI/touch scaling, and Windows/Linux rendering; Tauri v2 remains a clean fallback thanks to the headless Rust core).
2. **Tier-3 External Store Plugin Runtime:** **QuickJS (`rquickjs`)** with strict `plugin.toml` capability sandboxing (`net_hosts`, Keyring secrets, memory/time caps); optional WASM Component Model support deferred to a later phase.
3. **Public-Clean External Stores Policy:** XCVoxel is a **public open-source launcher** and ships **zero hardcoded private or personal services**. Private/self-hosted stores are added exclusively by users at runtime via generic, open mechanisms (`xcstore-v1`, Modrinth-compatible endpoints with optional Bearer/OAuth/API-Key auth, or `.xcvplugin` adapters).
4. **License & API Key Strategy:** **GPL-3.0-only** public repository. The Microsoft client ID can be replaced at compile time and needs the approval of Mojang (`aka.ms/mce-reviewappid`). CurseForge needs a key of the user's own: XCVoxel has none, and applying for one is not planned.

Decided along the way:

5. **One launcher per data folder.** A second start hands its request over, so two windows never show the same library. The command line may work next to it: the window notices changes in the database, and a locked file keeps both from starting the same instance.
6. **MCP is part of the command line** (`xcvoxel-cli mcp`), because assistants start it as a program of its own without a window. The settings write it into the lists of known assistants (`assistants.rs`), and the uninstaller takes it out again.
7. **Own installer script for Windows.** The template of cargo-packager took file types away from other programs and did not give them back. XCVoxel only registers its own links, and asks before it opens those of Modrinth and CurseForge.
8. **CurseForge answers are not cached**, because its terms forbid it. Servers that pass on its answers without a key are not used for the same reason.
9. **Minecraft's original skins** are loaded from Mojang and not part of the repository, and neither are the pictures of its items and blocks.
10. **No field for PermGen.** Java 8 and everything newer ignore it.
11. **Games start maximized only on Windows.** Other systems do not let a program change windows of another one.
