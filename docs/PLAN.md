# XCVoxel — Master Architecture & Implementation Plan

> **Status:** Planning / Architecture Blueprint  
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
3. **First-class modularity & External Store extensibility** — built-in stores (Modrinth, CurseForge, FTB, ATLauncher, Technic, Hangar, GitHub Releases) use the *exact same* `StoreProvider` abstraction as external, self-hosted, or community plugin stores (including zero-code self-hosted HTTP registries and sandboxed third-party store plugins).
4. **Modern 2026 Minecraft readiness** — native support for Minecraft's year-based releases (**26.1–26.4+**), **Java 25** auto-provisioning, **Generational ZGC** presets, **Vulkan vs. OpenGL** graphics backend toggles per instance, and updated save layouts (`world/players/data/`).
5. **Signature XC Design System** — Erik's **Aqua, Blue & Deep Black Dark Style** (`#070A0E` / `#0A0E14` blue-black surfaces paired with crisp `#00E5FF` Aqua and `#1E90FF` electric blue accents), plus modular `.toml` theme packs and selectable UI density (including Touch-friendly scaling).

---

## 2. Technology Stack & Architectural Trade-Offs

### 2.1 Core Principle: Headless Rust Engine First

Every piece of launcher logic — metadata resolution, authentication, downloads, Java provisioning, mod loader installation, store orchestration, plugin sandboxing, SQLite indexing, and game process supervision — lives in **UI-agnostic Rust library crates**. The UI crate is strictly a thin reactive view layer bound to a typed `LauncherController` command/event bus.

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
| **Real-World Launcher Proof** | **Pandora Launcher** (`Moulberry/PandoraLauncher`) | **Modrinth App** (`Theseus`), **XCMail** | **XC-Capture** (video app, simpler layout) | Siglauncher |
| **Low-End / Legacy GPU Support** | DX11 / Vulkan / Metal (verify fallback on old GPUs) | System WebView (broad fallback, WebKitGTK Linux quirks) | Best (built-in CPU software renderer) | `wgpu` + `tiny-skia` software fallback |
| **3D Skin Preview** | Custom isometric/3D software-to-texture or `wgpu` canvas | Trivial (`skinview3d` WebGL) | Custom `wgpu` texture | Custom `wgpu` shader |
| **License Compatibility** | Apache-2.0 (GPLv3 compatible) | MIT/Apache-2.0 (GPLv3 compatible) | GPLv3 (matches project license) | MIT (GPLv3 compatible) |

#### Decision
- **Primary Recommendation:** **Pure Rust with `gpui` + `gpui-component`** (Longbridge). It achieves true Prism-class performance (~25 MB RAM, instant startup, 120 FPS scrolling across massive mod lists and logs) while offering a modern Tailwind-inspired styling ergonomics and 60+ polished UI components (`shadcn/ui` caliber) to nail Modrinth's look and feel — all inside a single Rust workspace.
- **Pragmatic Fallback:** **Tauri v2 + Svelte 5 (or React 19) + Tailwind CSS**, sharing the *exact same* headless Rust crates (`crates/xcvoxel-*`). If during Phase 0 prototyping GPUI exhibits unacceptable driver/GPU issues on older target hardware (e.g., legacy Linux GPUs without Vulkan 1.2) or slows down rich-media UI iteration, switching the presentation shell to Tauri v2 requires zero core-engine rewrites.

### 2.3 Core Rust Dependency Stack

| Concern | Crate(s) | Rationale |
| :--- | :--- | :--- |
| Async Runtime | `tokio` (`rt-multi-thread`, `process`, `fs`, `sync`, `time`) | Industry-standard async I/O and process supervision |
| HTTP & TLS | `reqwest` (`rustls-tls`, `http2`, `gzip`, `brotli`, `zstd`, `stream`) + `rustls` (`ring`) | Pure-Rust TLS, HTTP/2 multiplexing, streaming downloads without OpenSSL pain |
| Local Database | `sqlx` (`sqlite`, `runtime-tokio`, `migrate`) or `rusqlite` (`bundled`) | Fast indexed metadata cache, playtime stats, search cache, store registry |
| Serialization | `serde`, `serde_json`, `toml` (`preserve_order`), `fastnbt` | Configs, Mojang/loader manifests, Packwiz `.toml`, Minecraft NBT (`level.dat`, `servers.dat`, player data) |
| Archives & Compression | `zip`, `tar`, `flate2`, `xz2`, `zstd`, `lzma-rs` | `.mrpack`, `.zip`, JAR inspection, Forge/NeoForge `client.lzma`, Adoptium `.tar.gz`/`.zip` |
| Hashing & Integrity | `sha1`, `sha2`, `md-5`, `murmur2` (custom 25-line CF whitespace-stripping impl), `ed25519-dalek` | Mojang SHA-1, Modrinth SHA-512, `xcstore` SHA-256/Ed25519 signatures, CurseForge Murmur2 |
| Secret Storage | `keyring` | OS-native credential vaults (Windows Credential Manager, Linux Secret Service, macOS Keychain) |
| Plugin Runtime | `rquickjs` (primary) + optional `extism` / `wasmtime` (Phase 7+) | Lightweight, fast, battle-tested sandboxed JS/TS plugin host (proven in `XC-Circuit`), zero bloat |
| Filesystem Utilities | `directories`, `walkdir`, `notify`, `reflink-copy`, `tempfile` | OS paths, mod-folder live watching, zero-copy CoW/hardlink deduplication, atomic writes |
| Diagnostics & Logging | `tracing`, `tracing-subscriber`, `thiserror`, `anyhow` | Structured diagnostics, clean typed domain errors |
| Internationalization | `fluent-bundle` or generated TOML tables (`locales/en.toml`, `locales/de.toml`) | English default + German + plugin-contributed locales |

---

## 3. High-Level System Architecture

```mermaid
flowchart TD
    UI["xcvoxel-ui (GPUI + gpui-component)"]
    CLI["xcvoxel-cli / --mcp Bridge"]
    CTRL["LauncherController (Typed Command & Event Bus)"]

    subgraph Core["Headless Rust Engine Workspace"]
        INST["xcvoxel-instance (Isolation, Components, Content, Worlds, Servers)"]
        META["xcvoxel-meta (Mojang Piston, Fabric, Quilt, Forge, NeoForge, Prism Meta)"]
        LAUNCH["xcvoxel-launch (Classpath, JVM Args, Vulkan/GL, Wrappers, Process/Logs)"]
        JAVA["xcvoxel-java (Auto-Detect, Mojang/Adoptium/Zulu Provisioner)"]
        AUTH["xcvoxel-auth (MSA OAuth2/XBL/XSTS, Authlib-Injector, Offline, Keyring)"]
        STORE["xcvoxel-store (StoreRegistry, Unified Search, Dep Resolver, Updater)"]
        PACK["xcvoxel-pack (.mrpack, CF zip, Prism zip, Packwiz, .xcvpack)"]
        NET["xcvoxel-net (HTTP/2 Queue, Per-Host Rate Limiter, CAS Blob Cache)"]
        PLUG["xcvoxel-plugin (plugin.toml, Capability Sandbox, QuickJS / WASM)"]
        DB["xcvoxel-db (SQLite Index, Cache, Playtime, Sync State)"]
    end

    subgraph Stores["Modular Store Providers (Equal Trait Citizens)"]
        S1["Modrinth (Labrinth v2/v3)"]
        S2["CurseForge (Core API v1)"]
        S3["FTB / ATLauncher / Technic / Hangar / GitHub"]
        S4["External Zero-Code Stores (xcstore-v1 / Self-Hosted)"]
        S5["Sandboxed Plugin Stores (.xcvplugin)"]
    end

    UI --> CTRL
    CLI --> CTRL
    CTRL --> INST
    CTRL --> LAUNCH
    CTRL --> STORE
    CTRL --> AUTH
    CTRL --> JAVA
    CTRL --> PACK
    CTRL --> PLUG

    INST --> DB
    INST --> META
    INST --> NET
    LAUNCH --> META
    LAUNCH --> JAVA
    LAUNCH --> AUTH
    PACK --> STORE
    PACK --> INST
    STORE --> NET
    STORE --> PLUG
    STORE --> S1
    STORE --> S2
    STORE --> S3
    STORE --> S4
    STORE --> S5
```

### 3.1 Cargo Workspace Layout

```text
XCVoxel/
├── Cargo.toml                         # Workspace root (edition 2024, resolver 3, centralized deps)
├── LICENSE                            # GPL-3.0-only
├── README.md                          # Project overview, build & contribute guide (English)
├── AGENTS.md                          # Guide for AI agents & contributors
├── CHANGELOG.md
├── docs/
│   ├── PLAN.md                        # This master blueprint
│   ├── specs/
│   │   ├── xcstore-v1.md              # Open External Store Protocol specification
│   │   ├── plugin-api.md              # Plugin manifest, capabilities & QuickJS SDK spec
│   │   └── instance-format.md         # Instance directory, instance.toml & .xcv.toml spec
│   └── adr/                           # Architecture Decision Records
├── crates/
│   ├── xcvoxel-core/                  # Shared domain types, IDs, SemVer/MC version comparator, errors, paths
│   ├── xcvoxel-db/                    # SQLite schema, migrations, cache & playtime queries
│   ├── xcvoxel-net/                   # Parallel download manager, per-host rate limiter, CAS blob cache, hardlinks
│   ├── xcvoxel-meta/                  # Mojang Piston Meta, Prism Meta fallback, Fabric/Quilt/Forge/NeoForge installers
│   ├── xcvoxel-java/                  # System JVM discovery, validation, Mojang/Adoptium/Zulu downloader
│   ├── xcvoxel-auth/                  # AuthProvider trait: MSA (OAuth2+XBL+XSTS+MC), Authlib-Injector, Offline, Keyring
│   ├── xcvoxel-instance/              # Instance lifecycle, component stack, JAR mod metadata scanner, NBT worlds/servers
│   ├── xcvoxel-launch/                # Launch planner, classpath/module-path, JVM flags, wrappers, process & log stream
│   ├── xcvoxel-store/                 # StoreProvider trait, StoreRegistry, unified search, cross-store dep & update engine
│   ├── xcvoxel-store-modrinth/        # Built-in Modrinth Labrinth v2/v3 provider
│   ├── xcvoxel-store-curseforge/      # Built-in CurseForge API v1 provider + Murmur2 + blocked-mod helper
│   ├── xcvoxel-store-builtin/         # Built-in FTB, ATLauncher, Technic, Hangar, GitHub Releases, xcstore-v1 providers
│   ├── xcvoxel-pack/                  # Importers & exporters (.mrpack, CF, Prism/MMC, Packwiz, .xcvpack)
│   ├── xcvoxel-plugin/                # plugin.toml loader, capability gatekeeper, QuickJS host, theme & locale registry
│   ├── xcvoxel-app/                   # LauncherController facade, task scheduler, event bus, settings, crash analyzer
│   ├── xcvoxel-ui/                    # GPUI + gpui-component desktop UI, Aqua-Blue-Black theme engine, views
│   └── xcvoxel-cli/                   # Headless CLI & optional `--mcp` stdio server
├── themes/                            # Bundled .toml themes (midnight-aqua.toml, abyss-oled.toml, graphite-aqua.toml)
├── locales/                           # Bundled translations (en.toml, de.toml)
├── plugins/                           # Example & optional bundled plugins (e.g., discord-rpc, dev-jar-sync)
├── sdk/                               # TypeScript `.d.ts` definitions & templates for external store/feature plugins
├── packaging/                         # Windows MSI/NSIS, Linux AppImage/Flatpak/.deb/.rpm, macOS .dmg
└── .github/workflows/                 # CI (fmt, clippy, unit/integration tests) & cross-platform release builds
```

---

## 4. Deep-Dive: Modular Architecture & External Store System

The modular architecture is XCVoxel's defining engineering advantage. Instead of hard-wiring Modrinth and CurseForge into views and download pipelines, XCVoxel defines **six pluggable extension traits**:

1. **`StoreProvider`** — Search, browse, inspect, download, fingerprint, and update mods, modpacks, resource packs, shaders, data packs, worlds, and plugins.
2. **`LoaderProvider`** — Resolve metadata and install mod loaders (Vanilla, Fabric, Quilt, NeoForge, Forge, LiteLoader, Cleanroom, Legacy Fabric, Babric, Ornithe, custom JSON patches).
3. **`AuthProvider`** — Authenticate accounts (Microsoft MSA, Authlib-Injector/Yggdrasil, Offline, custom enterprise/private auth).
4. **`PackFormat`** — Import and export modpack archives (`.mrpack`, CurseForge `.zip`, Prism/MultiMC `.zip`, FTB, ATLauncher, Technic, Packwiz, `.xcvpack`).
5. **`JavaProvider`** — Discover and download Java runtimes (Mojang Piston, Eclipse Adoptium Temurin, Azul Zulu, GraalVM).
6. **`LaunchHook`** — Pre-launch, wrapper, environment, and post-exit hooks (GameMode, MangoHud, dGPU/PRIME, Discord RPC, Gradle dev-jar auto-sync, custom scripts).

### 4.1 The `StoreProvider` Core Trait

Every built-in, self-hosted, and plugin store implements the same normalized contract:

```rust
#[async_trait]
pub trait StoreProvider: Send + Sync {
    fn descriptor(&self) -> &StoreDescriptor;
    fn capabilities(&self) -> StoreCapabilities;

    async fn search(&self, query: &SearchQuery) -> StoreResult<SearchPage>;
    async fn get_project(&self, project_id: &str) -> StoreResult<StoreProject>;
    async fn get_projects_batch(&self, ids: &[String]) -> StoreResult<Vec<StoreProject>>;
    async fn get_versions(&self, project_id: &str, filter: &VersionFilter) -> StoreResult<Vec<StoreVersion>>;

    /// Optional: identify installed local files via cryptographic or Murmur2 hashes.
    async fn lookup_hashes(&self, req: &HashLookupRequest) -> StoreResult<HashMap<String, StoreVersion>> {
        Err(StoreError::UnsupportedCapability("hash_lookup"))
    }

    /// Optional: check latest compatible version for a batch of tracked items.
    async fn check_updates(&self, req: &UpdateCheckRequest) -> StoreResult<HashMap<String, StoreVersion>> {
        // Default fallback iterates get_versions with rate-limit compliance
        ...
    }

    /// Optional: resolve a download URL or return ManualBrowserAction (e.g. CurseForge blocked mods).
    async fn resolve_download(&self, version: &StoreVersion, file: &StoreFile) -> StoreResult<DownloadResolution>;

    /// Optional: resolve modpack manifest for direct one-click install.
    async fn get_modpack_manifest(&self, project_id: &str, version_id: &str) -> StoreResult<PackInstallPlan> {
        Err(StoreError::UnsupportedCapability("modpacks"))
    }
}
```

Key normalized structures:
- `StoreDescriptor`: `id` (e.g. `modrinth`, `curseforge`, `custom:community-mods`), `name`, `tagline`, `icon_url`, `accent_color`, `trust_tier` (`BuiltIn`, `VerifiedCustom`, `UserAdded`, `Plugin`), `content_types` (`Mod`, `Modpack`, `ResourcePack`, `Shader`, `DataPack`, `World`, `Plugin`), `auth_status`.
- `StoreCapabilities`: bitflags for `SEARCH`, `FACET_LOADERS`, `FACET_VERSIONS`, `FACET_CATEGORIES`, `HASH_SHA512`, `HASH_SHA1`, `HASH_SHA256`, `HASH_MURMUR2`, `BATCH_UPDATES`, `MODPACKS`, `AUTH_OPTIONAL`, `AUTH_REQUIRED`, `CHANGELOGS`, `GALLERY`.
- `DownloadResolution`:
  - `DirectUrls { urls: Vec<String>, headers: HeaderMap, hashes: FileHashes, size: Option<u64> }`
  - `ManualRequired { browser_url: String, expected_filename: String, hashes: FileHashes, reason: String }` *(cleanly handles CurseForge `allowModDistribution: false` without breaking install pipelines!)*

### 4.2 Three Tiers of External Store Integration

#### Tier 1: Built-in Native Rust Store Crates (Toggleable in Settings)

| Store | API / Protocol | Hashing / Identification | Special Handling |
| :--- | :--- | :--- | :--- |
| **Modrinth** | Labrinth REST v2 (`/v2/search`, `/v2/project`, `/v2/projects`, `/v2/version_files`, `/v2/version_files/update`) + v3 where needed | `sha512`, `sha1` | Descriptive `User-Agent`, strict 300 req/min token-bucket rate limiter, always prefer batch endpoints |
| **CurseForge** | Core API v1 (`api.curseforge.com/v1`, gameId `432`, classIds: Mods `6`, Resource Packs `12`, Worlds `17`, Modpacks `4471`, Shaders `6552`, Data Packs `6945`) | Murmur2 (seed `1`, bytes `0x09`, `0x0A`, `0x0D`, `0x20` stripped) via `/v1/fingerprints/432` | Requires `x-api-key` (build-time key or user-entered key in Keyring); honors `allowModDistribution == false` / `downloadUrl == null` with a **Browser-Assist Queue** that opens URLs, watches the user's `Downloads` folder, verifies hash, and auto-imports! |
| **FTB** | `api.feed-the-beast.com/v1/modpacks/` | SHA-1 / file manifest | Public & private pack codes, custom `User-Agent`, delegates CF-hosted files cleanly |
| **ATLauncher** | `api.atlauncher.com/v1/` & GraphQL v2 | SHA-1 / MD5 | Pack catalog + optional mod selection dialog during install |
| **Technic / Solder** | `api.technicpack.net` + arbitrary self-hosted Solder URLs | MD5 / SHA-1 | Supports public, hidden (by slug), and token-protected private Solder packs |
| **Hangar (PaperMC)** | `hangar.papermc.io/api/v1` | SHA-256 | Plugins & server-pack content discovery |
| **GitHub Releases** | `api.github.com/repos/{owner}/{repo}/releases` | SHA-256 / asset match | Subscribe to any GitHub repo as a tracked external mod source with automatic update checks & optional GitHub PAT for higher rate limits |

#### Tier 2: Zero-Code External Stores (Paste URL → Instant Store!)

Users can add external or self-hosted stores directly in **Settings → Stores → Add External Store** without writing a single line of plugin code:

1. **Modrinth-Compatible Endpoint Mode** *(ideal for self-hosted Labrinth-compatible platforms)*:
   - Point XCVoxel at any base URL implementing Modrinth's `/v2/search`, `/v2/project/{id}`, `/v2/project/{id}/version`, and `/v2/version_files` contract.
   - Optional authentication: **None**, **Bearer Token**, **Custom Header (`X-Api-Key`)**, or **OAuth2 / Token Bridge** (stored exclusively in OS Keyring).
2. **XCVoxel Open Store Protocol (`xcstore-v1`)**:
   - A clean, lightweight, open JSON specification designed so a friend group, server network, or static web host (GitHub Pages, Nginx, S3, or any self-hosted registry) can publish a full mod/modpack store in minutes — completely generic with zero private service references baked into XCVoxel.
   - Discovery file at `https://<host>/xcstore.json`:
     ```json
     {
       "specVersion": 1,
       "id": "example-community-store",
       "name": "Example Mod Registry",
       "description": "Self-hosted mods and server packs",
       "iconUrl": "https://mods.example.org/icon.png",
       "accentColor": "#00E5FF",
       "mode": "dynamic",
       "apiBase": "https://mods.example.org/api/v1",
       "staticCatalogUrl": null,
       "auth": {
         "type": "bearer_optional",
         "loginUrl": "https://mods.example.org/launcher-auth"
       },
       "publicKeyEd25519": "base64-optional-signature-key",
       "capabilities": ["search", "versions", "hash_sha512", "modpacks", "changelogs"],
       "contentTypes": ["mod", "modpack", "resourcepack", "shader", "datapack"]
     }
     ```
   - **Static Mode (`mode: "static"`):** Fetches a single `catalog.json` (with `ETag` / `If-None-Match` caching) and performs instant client-side full-text & facet filtering in Rust! Perfect for hosting custom server modpacks on a static file server with zero backend maintenance.
   - **Dynamic Mode (`mode: "dynamic"`):** Clean REST endpoints (`/v1/search`, `/v1/projects/{id}`, `/v1/projects/{id}/versions`, `/v1/hashes/lookup`, `/v1/updates`).
   - **Security Guardrails:** HTTPS mandatory (HTTP allowed only for `localhost` / `127.0.0.1` / explicit LAN opt-in); every downloadable artifact must provide a `sha256` or `sha512` checksum; optional Ed25519 signature verification on manifests.

#### Tier 3: Sandboxed External Store & Feature Plugins (`.xcvplugin`)

For third-party stores with completely custom APIs, scraping/pagination quirks, custom auth flows, or launcher feature extensions:

- **Format:** Directory or `.xcvplugin` ZIP archive under `<data_dir>/plugins/<plugin-id>/` containing `plugin.toml` + `index.js` (or TypeScript stripped via AST loader, mirroring Erik's proven `XC-Circuit` pattern) + optional `locales/` and `assets/`.
- **Runtime:** Embedded **QuickJS** (`rquickjs`) executing inside an isolated worker pool with strict execution timeouts and memory caps (e.g., 64 MB heap, 10 s per call). Future Phase 7 adds optional **WASM Component Model** (`wasmtime` / WIT interface) for Rust/Go/C++ plugins using the exact same capability boundary.
- **Explicit Capability Sandbox (`plugin.toml`):**
  ```toml
  id = "community.example-store"
  name = "Example Mod Store"
  version = "1.0.0"
  api_version = 1
  entry = "index.js"
  kind = ["store"]

  [permissions]
  net_hosts = ["api.examplestore.net", "cdn.examplestore.net"]
  secrets = ["api_token"]
  # Plugins NEVER receive raw filesystem, process-spawn, or arbitrary network access.

  [store]
  content_types = ["mod", "resourcepack", "shader"]
  capabilities = ["search", "versions", "hash_sha256"]

  [[settings]]
  key = "api_token"
  label = "API Token"
  kind = "secret"
  required = false
  ```
- **Host-Enforced Security:**
  - All HTTP calls go through `xc.http.fetch(req)` implemented in Rust `xcvoxel-net`, which validates the target host against `permissions.net_hosts`, applies per-host rate limits, injects secret headers from Keyring without exposing raw secrets to logs, and enforces HTTPS.
  - All downloaded files are fetched & hash-verified by Rust `xcvoxel-net` — plugin code returns metadata and URLs, never writes arbitrary paths on disk!
  - Installing an external plugin displays a clear **Permission Review Dialog** showing exact allowed domains, secrets, and capabilities.

### 4.3 Cross-Store Intelligence (Unified Search, Dependency Resolution & Updates)

1. **Unified Multi-Store Search:** Discover can target a single store (full store-native facets) OR **"All Enabled Stores"** (concurrent fan-out query with per-store timeouts, merged ranking, store badge chips, and visual grouping when the same mod exists on both Modrinth and CurseForge!).
2. **Smart Cross-Store Dependency Resolver:**
   - When installing a mod from Store A (e.g., a custom self-hosted store or CurseForge), XCVoxel inspects both store-declared dependencies AND embedded JAR metadata (`fabric.mod.json`, `quilt.mod.json`, `META-INF/neoforge.mods.toml`, `META-INF/mods.toml`).
   - Resolves missing dependencies first in the originating store, then falls back to enabled priority stores (user-configurable store priority order, e.g., `Custom Store → Modrinth → CurseForge`) by matching canonical mod IDs / slugs.
3. **Packwiz-Compatible Local Tracking (`.index/*.xcv.toml`):**
   - Every managed mod/resourcepack/shader/datapack gets a tiny metadata sidecar in `instance/.index/<filename>.xcv.toml` storing: `store_id`, `project_id`, `version_id`, `filename`, `hashes` (`sha512`, `sha1`, `sha256`, `murmur2`), `pinned` (lock version), `installed_as_dependency`, and `side`.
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
   - XCVoxel provides a dedicated per-instance **Graphics Backend Override** (`Default (Game Managed)`, `Force Vulkan`, `Force OpenGL Legacy Fallback`) + optional Windows DXGI present toggle, AND the Crash Analyzer detects `VK_ERROR_DEVICE_LOST` to offer a one-click *"Retry with OpenGL Fallback"* button!
4. **Updated Memory & GC Defaults:**
   - Defaults to **4 GB `-Xmx`** (or dynamic 25% of system RAM capped sensibly) for MC 26.1+, and 2–4 GB for earlier versions.
   - Ships curated, selectable **JVM Flag Presets**:
     - *Modern Low-Latency (Generational ZGC)*: `-XX:+UseZGC -XX:+ZGenerational` (Java 21/25+)
     - *Balanced (G1GC Tuned)*: clean client-focused G1GC pause target flags
     - *Minimal / Low-RAM (4 GB System Mode)*: compact heap + Serial/G1 tuning for older laptops
     - *Custom*: raw editable flag list
5. **Updated World Save Paths:** Worlds & player-data inspector supports both legacy `saves/<world>/playerdata/<uuid>.dat` and Minecraft 26.x `saves/<world>/players/data/<uuid>.dat`.
6. **Quick Play Support:** Native `--quickPlaySingleplayer "<folder>"`, `--quickPlayMultiplayer "<host:port>"`, and `--quickPlayRealms "<id>"` launching directly from Home cards, Worlds tab, and Servers tab!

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
    XCVoxel->>Browser: Open OAuth2 PKCE URL (127.0.0.1 loopback) or show Device Code
    Browser->>MSA: User signs in (scope: XboxLive.signin offline_access)
    MSA-->>XCVoxel: Authorization Code -> Access Token + Refresh Token
    XCVoxel->>Vault: Store Refresh Token (encrypted by OS)
    XCVoxel->>XBL: POST /user/authenticate (RpsTicket: d=<access_token>)
    XBL-->>XCVoxel: XBL Token + User Hash (uhs)
    XCVoxel->>XBL: POST xsts.auth.xboxlive.com/xsts/authorize (RelyingParty: rp://api.minecraftservices.com/)
    XBL-->>XCVoxel: XSTS Token (handle error codes: 2148916233 no Xbox, 2148916238 child account)
    XCVoxel->>MC: POST /authentication/login_with_xbox ("XBL3.0 x=<uhs>;<xsts>")
    MC-->>XCVoxel: Minecraft Bearer Token (24h TTL)
    XCVoxel->>MC: GET /entitlements/mcstore + GET /minecraft/profile
    MC-->>XCVoxel: Ownership verified + UUID, Username, Skins, Capes
```

> [!IMPORTANT]
> **Mojang Azure App Registration Approval (`aka.ms/mce-reviewappid`)**  
> Calling `api.minecraftservices.com/authentication/login_with_xbox` with an unapproved Azure Client ID returns **HTTP 403 (`Invalid app registration`)**.  
> **Mitigation Plan:**
> 1. Register an official Azure Entra ID App for **XCVoxel** (personal Microsoft accounts / consumers tenant, public client loopback `http://127.0.0.1` + device code flow, compliant name without "Minecraft"/"Mojang") and submit the Mojang review form (`aka.ms/mce-reviewappid`) **immediately after Phase 1 produces a working repo/README**, because approval can take weeks to months.
> 2. Never hardcode another launcher's Client ID in the repository.
> 3. Support compile-time injection (`XCVOXEL_MSA_CLIENT_ID`) AND an advanced runtime override in `Settings → Accounts → Custom MSA Client ID` so self-builders and developers can test immediately.
> 4. Support **Offline Mode** (local testing / LAN) and **Authlib-Injector** (`--javaagent:authlib-injector.jar=<url>` for Ely.by, LittleSkin, or private Yggdrasil servers) through the same `AuthProvider` trait.

### 5.5 Content-Addressable Storage (CAS) & Deduplication

```text
<XCVOXEL_DATA_DIR>/                  # Default: %APPDATA%/XCVoxel | ~/.local/share/XCVoxel | or ./data/ in Portable Mode
├── config.toml                      # Global launcher preferences
├── xcvoxel.db                       # SQLite index (cached metadata, playtime, store configs, search cache)
├── accounts.json                    # Public account metadata (UUID, username, skin URL; tokens live ONLY in OS Keyring!)
├── assets/                          # Shared Mojang assets (indexes/ + objects/<2-char-prefix>/<sha1>)
├── libraries/                       # Shared Maven library cache
├── cache/
│   ├── blobs/sha512/<prefix>/<hash> # Global CAS for mods, resource packs, shaders, icons
│   ├── meta/                        # Cached Mojang/loader/store JSON + ETags
│   └── images/                      # Decoded & resized WebP/PNG thumbnails for instant UI scrolling
├── runtimes/                        # Managed Java runtimes (temurin-25, temurin-21, temurin-17, temurin-8)
├── plugins/                         # Installed external plugins (.xcvplugin / folders)
├── themes/                          # User & bundled .toml theme packs
└── instances/
    └── <instance-slug>/
        ├── instance.toml            # Instance config, overrides, playtime, group, linked pack
        ├── components.json          # Ordered Prism-style version component stack (MC, LWJGL, loader, patches)
        ├── patches/                 # Custom per-instance JSON component overrides
        ├── .index/                  # Packwiz-compatible .xcv.toml lockfiles for every tracked content item
        └── minecraft/               # Isolated game working directory
            ├── mods/
            ├── config/
            ├── resourcepacks/
            ├── shaderpacks/
            ├── saves/
            ├── screenshots/
            ├── logs/
            ├── crash-reports/
            └── servers.dat
```

- **Hardlink / CoW Reflink Optimization:** When installing a mod or cloning an instance, immutable files (`.jar`, `.zip` packs) already present in `cache/blobs/` are linked via `reflink-copy` (Btrfs/XFS/APFS) or OS hardlinks (NTFS/ext4) with automatic copy fallback across mount points. Mutable files (`config/`, `options.txt`, `saves/`) are always copied cleanly.

---

## 6. UI/UX & Aqua-Blue-Black Design System

### 6.1 Visual Identity: XC Midnight Aqua

Derived directly from Erik's established XC dark visual language (`XC-Circuit` `midnight.toml` & `graphite.toml`), elevated for a modern media-rich launcher:

| Token | Hex | Role |
| :--- | :--- | :--- |
| `--bg-void` | `#070A0E` | Outer window frame, custom titlebar, left icon rail |
| `--bg-base` | `#0A0E14` | Primary page canvas |
| `--bg-surface` | `#101720` | Instance cards, sidebars, filter panels, tables |
| `--bg-elevated` | `#16202C` | Hover cards, popovers, dropdown menus, modals |
| `--bg-input` | `#1C2836` | Text inputs, search bar, log filter bar, chips |
| `--border-subtle` | `#1B2734` | Hairline dividers between list rows & regions |
| `--border-default` | `#243445` | Standard card & input borders |
| `--border-strong` | `#32485E` | Hovered borders & focused containers |
| `--accent-aqua` | `#00E5FF` | Primary brand accent, active rail indicator, focus ring, primary links |
| `--accent-aqua-soft` | `#00E5FF1C` | Active nav pill, selected row highlight, tag tint |
| `--accent-blue` | `#1E90FF` | Secondary accent, subtle brand gradient (`#00E5FF` → `#1E90FF`), info highlights |
| `--status-play` | `#2EE67A` | Play CTA button, running pulse dot, up-to-date checkmark |
| `--status-warn` | `#FFB454` | Update available badge, Java mismatch warning |
| `--status-danger` | `#FF5C7C` | Kill process, crash indicator, destructive actions |
| `--text-primary` | `#E6F2F6` | Headings, titles, primary labels |
| `--text-secondary` | `#9AB0BC` | Descriptions, metadata subtitles, loader/version tags |
| `--text-muted` | `#637A88` | Timestamps, subtle hints, disabled text |

**Bundled Themes (all editable via `.toml`):**
1. **XC Midnight Aqua** *(Default)* — Deep blue-black `#070A0E` / `#101720` + `#00E5FF` Aqua.
2. **XC Abyss OLED** — Pure `#000000` / `#060A0F` void black + `#00E5FF` Aqua for OLED monitors.
3. **XC Graphite Aqua** — Neutral dark charcoal `#18191C` / `#232529` + `#00D8F0` Aqua (matching `XC-Circuit`).
4. **Custom User Themes** — Drop any `.toml` file into `themes/` (with optional subtle background image / CatPack-style corner artwork toggle).

**Typography & Density:**
- **UI Font:** `Inter` (bundled variable/Regular+Medium+SemiBold+Bold) with crisp subpixel rendering.
- **Monospace Font:** `JetBrains Mono` for console logs, JVM arguments, hashes, and JSON/TOML editors.
- **Density Modes:** `Compact` (Prism-dense power view), `Default` (balanced Modrinth card rhythm), and `Touch` (larger hit targets for Surface Pro 9 touch/pen).

### 6.2 Application Layout & Navigation Map

```text
┌─────────────────────────────────────────────────────────────────────────────────────────┐
│ [XC] XCVoxel   [ Search / Ctrl+K ...            ]  [⬇ 2 tasks 42 MB/s] [●2] [🧑 Erik] ─ □ × │
├────┬────────────────────────────────────────────────────────────────────────────────────┤
│ 🏠 │  PLAY / LIBRARY                              [+ New Instance] [Import] [Grid|List] │
│    │  ───────────────────────────────────────────────────────────────────────────────── │
│ 🔍 │  JUMP IN (Quick Play)                                                              │
│    │  ┌──────────────────┐ ┌──────────────────┐ ┌──────────────────┐                    │
│ 🧑 │  │ [Icon] Fabric 26 │ │ [Icon] ATM 10    │ │ [Icon] Dev 26.4  │                    │
│    │  │ MC 26.4 • Fabric │ │ MC 1.21.1 • Neo  │ │ MC 26.4 • OpenGL │                    │
│ 🧩 │  │ [▶ Play] [🌍 W1] │ │ [▶ Play] [🌐 S1] │ │ [■ Stop] [📋 Log]│                    │
│    │  └──────────────────┘ └──────────────────┘ └──────────────────┘                    │
│ ⬇  │                                                                                    │
│ ── │  ALL INSTANCES   Filter: [All] [Fabric] [NeoForge] [Running]   Group: [Default ▾]  │
│ 📌 │  ▸ Survival Packs (4)                                                              │
│ P1 │    ┌────────────┐ ┌────────────┐ ┌────────────┐ ┌────────────┐                     │
│ P2 │    │  Card 1    │ │  Card 2    │ │  Card 3    │ │  Card 4    │                     │
│    │    └────────────┘ └────────────┘ └────────────┘ └────────────┘                     │
│ ── │  ▸ Mod Development (2)                                                             │
│ ⚙  │    ...                                                                             │
└────┴────────────────────────────────────────────────────────────────────────────────────┘
```

### 6.3 Core Views & Feature Parity Matrix (Modrinth UX + Prism Depth)

| View / Area | Modrinth-Grade UX | Prism-Grade Power Features |
| :--- | :--- | :--- |
| **Home / Play** | "Jump In" recent row with Quick-Play world/server buttons, modern card grid, smooth hover launch CTA, custom icon picker | Collapsible groups, multi-select batch bar (group/update/export/delete), right-click context menu (Launch Offline, Kill, Open Folder, Clone, Edit, Export), Grid / List / Compact density |
| **Discover (Multi-Store)** | Tabs for Modpacks / Mods / Resource Packs / Shaders / Data Packs / Worlds, faceted left sidebar, rich Markdown project page, gallery lightbox, version matrix, instant "Install to Instance" selector | **Store Switcher + Unified Multi-Store Search**, custom/external store tabs (self-hosted `xcstore-v1`, Modrinth-compatible endpoints, GitHub, FTB, ATLauncher, Technic, Hangar, Plugins), source badges, raw dependency inspector, CurseForge blocked-mod browser-assist queue |
| **Instance Detail** | Clean header banner with icon, MC+loader pill, Play/Kill button, playtime badge, tabbed workspace | **7 Dedicated Tabs:** `Content` (Mods/RP/Shaders/Datapacks), `Worlds` (NBT metadata, backup/export, Quick Play), `Servers` (NBT + live ping + Quick Play), `Screenshots` (gallery + copy/export), `Logs` (live 100k+ line console, Crash Analyzer, mclo.gs upload), `Components` (editable MC/LWJGL/Loader/Patches stack!), `Settings` (Java, RAM, ZGC/G1GC, Vulkan/OpenGL override, Wrappers, Env, Sync Groups) |
| **Content Manager** | Toggle switches, icons, author, one-click "+ Add Content", one-click "Update All" | Real JAR metadata inspection (`fabric.mod.json` / `neoforge.mods.toml`), duplicate & conflict detector, missing-dependency resolver across stores, version pinning (lock), rollback to prior version, bulk enable/disable/delete, drag-and-drop JAR import |
| **Skins & Capes** | Visual skin library, Classic/Slim toggle, cape picker, animated preview, one-click Mojang sync | Per-account skin library, offline/local skin archive backup |
| **Stores & Plugins** | Clean toggle cards for built-in stores + "Add External Store" modal (paste URL) | Full capability & permission viewer, rate-limit diagnostics, API key management (Keyring), `.xcvplugin` installer/updater, `xcstore-v1` manifest validator, store search priority order |
| **Downloads & Tasks** | Global top-bar pill expanding into clean task drawer | Pause/resume/cancel individual jobs, bandwidth throttle, retry failed downloads, CAS cache size inspector & garbage collector |
| **Command Palette (`Ctrl+K`)** | Instant Spotlight-style overlay | Launch any instance, Quick-Play world/server, switch account, jump to Discover/Settings, open logs, kill running instance |

---

## 7. Security, Privacy & Reliability Engineering

1. **Zero Telemetry & Zero Ads:** No analytics, no tracking beacons, no sponsored placements. Outbound requests happen strictly to configured Mojang, loader, Java, and store APIs.
2. **OS Keyring Secret Isolation:** Microsoft OAuth refresh tokens, Minecraft access tokens, CurseForge API keys, GitHub PATs, and external store tokens are stored exclusively via OS credential vaults (`keyring`) — never written in plaintext to `config.toml` or `xcvoxel.db`.
3. **Mandatory Integrity Verification:** Every downloaded JAR, Minecraft asset, Java runtime archive, and store artifact is verified against SHA-512 / SHA-256 / SHA-1 before being committed into the CAS blob store or instance folder.
4. **Path Traversal Defense:** All archive extractors (`.mrpack`, `.zip`, CurseForge, Prism imports, external stores) canonicalize and strictly reject `..`, symlinks escaping target roots, or absolute paths.
5. **Log Scrubbing:** Both live export and `mclo.gs` uploads automatically redact access tokens, session IDs, user home paths, and local IPs before transmission.
6. **Atomic Config & DB Writes:** All TOML/JSON files are written to temporary files and atomically renamed; SQLite runs in WAL mode with foreign keys enabled so crashes never corrupt instance metadata.
7. **Plugin Capability Containment:** Sandboxed store plugins cannot touch the filesystem, spawn processes, or contact hosts outside their declared `permissions.net_hosts`.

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
- [x] **`xcvoxel-auth`:** Microsoft OAuth2 Device Code → XBL → XSTS → Minecraft Services → Profile flow with OS Keyring secret storage (`keyring`, zero plaintext tokens), silent refresh, standard Java-compatible Offline UUID provider, and Authlib-Injector model support. *(Submit Mojang Azure Client ID review via `aka.ms/mce-reviewappid` when ready for public release.)*
- [x] **`xcvoxel-launch`:** Isolated instance preparation, full launch argument builder, JVM flag presets (Generational ZGC for Java 21/25, G1GC, Low-RAM), **MC 26.x Vulkan/OpenGL `options.txt` graphics toggle**, Quick Play flags, safe path-traversal-guarded natives extraction, live stdout/stderr streaming, crash hint detection (including `VK_ERROR_DEVICE_LOST` -> 1-click OpenGL fallback), playtime recording, and Force Kill.
- [x] **UI Wiring:** Accounts manager (Microsoft Device Code + Custom Client ID override + Offline), Java runtimes & RAM settings, live Mojang version creator, Downloads progress queue, Play hub launch/kill/running state, and live Console/Logs view.
- [x] **Exit Criteria:** Verified live against Mojang Piston Meta v2 (`26.4.1` Java 25 & `1.21.11` Java 21) and cold end-to-end download + boot + live log capture + Force Kill of real Vanilla Minecraft **26.4.1**.

### Phase 2 — Mod Loaders & Prism-Grade Component Stack (Milestone: All Major Loaders + Editable Components)
**Goal:** First-class support for all major mod loaders plus Prism's transparent version component system.
- [ ] Implement `LoaderProvider` implementations:
  - **Fabric** (`meta.fabricmc.net`)
  - **Quilt** (`meta.quiltmc.org`)
  - **NeoForge** (Maven + native Rust `install_profile.json` & `client.lzma` processor runner with output caching)
  - **Forge** (modern 1.13+ processor runner + legacy Forge support)
  - **Prism Meta fallback** (`meta.prismlauncher.org/v1/`) for LWJGL overrides, LiteLoader, Cleanroom, Legacy Fabric, Babric, Ornithe.
- [ ] Build the **Instance Components Tab**: inspect ordered component stack, change Minecraft or loader version in place, override LWJGL version, add/edit/remove custom JSON component patches, and add Java agents.
- [ ] Build **JAR Metadata Inspector** (`xcvoxel-instance`): parse `fabric.mod.json`, `quilt.mod.json`, `META-INF/neoforge.mods.toml`, `META-INF/mods.toml`, and `pack.mcmeta` directly from archives to display real mod names, versions, icons, authors, declared dependencies, and conflicts even for locally dropped files!
- [ ] **Exit Criteria:** Launch Fabric 26.4, NeoForge 1.21.x, and Forge 1.20.1 instances with real mods loaded; change loader version cleanly without recreating the instance.

### Phase 3 — Modular Store Core, Modrinth & CurseForge (Milestone: Full Multi-Store Discover & Content Manager)
**Goal:** Deliver the unified `StoreRegistry`, first-party Modrinth & CurseForge providers, and the Modrinth-style Discover + Content experience.
- [ ] **`xcvoxel-store`:** `StoreProvider` trait, `StoreRegistry`, Unified Multi-Store Search fan-out, store priority configuration, cross-store dependency resolver, Packwiz-compatible `.index/*.xcv.toml` tracker, and batch update engine.
- [ ] **`xcvoxel-store-modrinth`:** Labrinth v2/v3 search, facets, rich project details, gallery, versions, changelogs, batch SHA-512/SHA-1 hash lookups (`/v2/version_files` & `/v2/version_files/update`).
- [ ] **`xcvoxel-store-curseforge`:** Core API v1 integration (`x-api-key` in Keyring), Murmur2 (seed 1) fingerprinting, category/loader mapping, and **Blocked-Mod Browser-Assist Queue** (opens CurseForge download pages, monitors user Downloads dir, validates fingerprint/filename, auto-moves into instance).
- [ ] **UI:** Discover page (Modpacks/Mods/Resource Packs/Shaders/Data Packs/Worlds, single-store & unified search, faceted sidebar, Markdown project detail view with gallery & version matrix) + Instance Content tab (enable/disable toggles, update badges, version lock, bulk actions, conflict/missing-dep banners, drag-and-drop JAR install).
- [ ] **Exit Criteria:** Search, install, toggle, pin, resolve dependencies, and batch-update mods, resource packs, and shaders seamlessly across Modrinth and CurseForge.

### Phase 4 — External Stores, `xcstore-v1`, Built-in Ecosystem Stores & Plugin Sandbox (Milestone: Open Store Ecosystem)
**Goal:** Fulfill XCVoxel's core differentiator — seamless external & self-hosted stores plus sandboxed third-party store plugins.
- [ ] **`xcstore-v1` Open Store Protocol (`docs/specs/xcstore-v1.md`):**
  - Implement Static (`catalog.json` + ETag + instant Rust local search) and Dynamic REST clients.
  - Implement **Modrinth-Compatible External Endpoint** connector (with Bearer / API-Key / OAuth token support for arbitrary self-hosted registries).
  - Support optional Ed25519 manifest signature verification.
- [ ] **Additional Built-in Modular Stores (`xcvoxel-store-builtin`):**
  - **FTB** (`api.feed-the-beast.com/v1/modpacks/`)
  - **ATLauncher** (`api.atlauncher.com/v1/` & v2)
  - **Technic & Self-Hosted Solder**
  - **Hangar** (`hangar.papermc.io/api/v1`)
  - **GitHub Releases** (track any repo as a mod/pack source!)
- [ ] **`xcvoxel-plugin` Sandboxed Plugin Runtime:**
  - `plugin.toml` manifest parser + capability permission model (`net_hosts`, `secrets`, `store`, `launch_hook`, `theme`, `locale`).
  - `rquickjs` isolated worker host exposing safe `xc.http`, `xc.crypto`, `xc.store`, `xc.settings` APIs with memory & timeout guards.
  - Publish TypeScript SDK (`sdk/xcvoxel-plugin.d.ts`) + two reference example store plugins.
- [ ] **UI:** Stores & Plugins manager (enable/disable stores, reorder dependency priority, **"Add External Store"** wizard with live manifest validation, `.xcvplugin` installer with explicit Permission Review dialog, declarative plugin settings pages).
- [ ] **Exit Criteria:** Add a local/self-hosted `xcstore-v1` static store, a Modrinth-compatible endpoint, a GitHub Releases mod source, and a QuickJS external store plugin — all searchable in Unified Discover and update-checked alongside Modrinth/CurseForge.

### Phase 5 — Prism Power Features: Worlds, Servers, Screenshots, Diagnostics & Pack Import/Export
**Goal:** Reach full feature parity with Prism Launcher + Modrinth App's quality-of-life ecosystem.
- [ ] **`xcvoxel-pack` Importers & Exporters:**
  - Import: `.mrpack`, CurseForge `.zip`, Prism/MultiMC `.zip` (`mmc-pack.json` + `instance.cfg`), FTB, ATLauncher, Technic, Packwiz `pack.toml`, and **One-Click Migration Wizard** from existing Prism Launcher / Modrinth App / Official Launcher directories!
  - Export: `.mrpack`, Prism-compatible `.zip`, Packwiz folder, and `.xcvpack` (multi-store aware, preserving external/self-hosted store references!) with interactive file-tree picker.
- [ ] **Worlds Manager:** `fastnbt` parser for `level.dat` + player data (`playerdata/` and 26.x `players/data/`), Quick Play launch, ZIP backup/restore, clone, rename, delete, per-world datapack manager.
- [ ] **Servers Manager:** `servers.dat` NBT editor, async Minecraft Server List Ping (live MOTD, icon, player count, latency), Quick Play direct join, drag-to-reorder.
- [ ] **Screenshots Manager:** Fast thumbnail gallery, lightbox viewer, copy image to clipboard, rename, delete, batch export.
- [ ] **Crash Report Analyzer & Log Sharing:** Pattern-based analyzer (Java version mismatch e.g. class 69.0 vs 65.0, missing mod dependencies, mixin culprit extraction, `VK_ERROR_DEVICE_LOST` → one-click OpenGL fallback, OutOfMemoryError → RAM bump suggestion) + one-click scrubbed **`mclo.gs`** upload.
- [ ] **Advanced Launch Settings:** Custom Pre-launch / Wrapper / Post-exit commands, Environment Variables editor, Linux performance toggles (Feral GameMode, MangoHud, dGPU/PRIME, Wayland), **Instance Sync Groups** (sync `options.txt`, `servers.dat`, keybinds across chosen instances).
- [ ] **Skins & Capes Page:** Skin library, Classic/Slim model switch, cape selector, animated player preview, Mojang profile sync.

### Phase 6 — Polish, Power Workflows, Accessibility & Cross-Platform Distribution
**Goal:** Release-quality polish, developer workflows, and automated builds.
- [ ] **Command Palette (`Ctrl+K`)** & customizable keyboard shortcuts.
- [ ] **Theme Studio & Density Modes:** Live theme preview/switcher (Midnight Aqua, Abyss OLED, Graphite Aqua, custom `.toml`), `Compact` / `Default` / `Touch` UI density scaling, optional CatPack-style corner artwork toggle.
- [ ] **Optional Modular Power Plugins:**
  - Discord Rich Presence plugin
  - **Mod Dev Auto-Sync plugin** (watch local Gradle `build/libs/*.jar` and refresh into a target dev instance on launch)
  - **Headless CLI & MCP Bridge (`xcvoxel --mcp`)** for scripting and AI-assisted crash diagnosis / mod management.
- [ ] **Self-Updater & Packaging:** Signed GitHub Releases artifacts: Windows installer (`.msi`/`.exe`) + Portable ZIP, Linux AppImage / Flatpak / `.deb` / `.rpm`, macOS Universal `.dmg`.
- [ ] **Comprehensive Verification:** Automated integration tests (mock HTTP servers for Mojang/Modrinth/CurseForge/`xcstore-v1`, Forge/NeoForge processor unit tests, NBT world/server tests, path-traversal fuzzing, plugin sandbox escape tests) + real-world performance benchmarks (startup ms, idle RAM, 500-mod scroll FPS, 100k-line log stream).

---

## 9. Risk Register & Engineering Mitigations

| Risk | Impact | Mitigation |
| :--- | :--- | :--- |
| **Mojang Azure Client ID approval delay (`403 Invalid app registration`)** | Blocks out-of-the-box Microsoft login for public users until approved | Submit `aka.ms/mce-reviewappid` early in Phase 1; support build-time & runtime custom Client IDs; implement Offline & Authlib-Injector auth in parallel so development is never blocked |
| **CurseForge `allowModDistribution: false` & API Key ToS** | Certain popular CF mods cannot be downloaded directly via API | Comply strictly with CurseForge ToS; build a smooth Browser-Assist Queue watching the Downloads folder with automatic Murmur2 hash verification; support user-supplied API keys alongside an approved launcher key |
| **GPUI pre-1.0 API churn or legacy GPU compatibility (e.g. old AMD HD 5000)** | Build breakages or inability to run on very old hardware | Pin exact `gpui` / `gpui-component` revisions; keep UI strictly thin over headless Rust crates; test early in Phase 0 on Windows & Linux and retain Tauri v2 as a zero-engine-rewrite contingency |
| **Minecraft 26.x Vulkan driver crashes (`VK_ERROR_DEVICE_LOST`)** | Game crashes on window resize on affected GPU drivers | Provide first-class per-instance Vulkan/OpenGL override in Launch Settings + automatic Crash Analyzer detection with one-click OpenGL retry |
| **Forge / NeoForge installer format drift across MC versions** | Loader installation breaks on new Minecraft drops | Keep `LoaderProvider` modular with both upstream installer processor execution and `meta.prismlauncher.org` fallback; cover real installer fixtures in CI |
| **Malicious or buggy third-party store plugins** | Security risk or launcher crashes | Enforce strict capability sandboxing (`net_hosts` allowlist, zero FS/process access, Rust-side hash verification, QuickJS memory/time limits, explicit user permission prompt) |
| **Modrinth 300 req/min rate limit** | HTTP 429 failures when checking large modpacks | Always use batch endpoints (`/v2/projects`, `/v2/version_files`, `/v2/version_files/update`), SQLite metadata caching with TTL/ETags, and a per-host token-bucket limiter in `xcvoxel-net` |

---

## 10. Confirmed Architecture Decisions

All foundational decisions are locked in for Phase 0:

1. **UI Stack:** **Pure Rust with `gpui` + `gpui-component`** (with a Phase 0 validation gate covering startup speed, idle RAM, HiDPI/touch scaling, and Windows/Linux rendering; Tauri v2 remains a clean fallback thanks to the headless Rust core).
2. **Tier-3 External Store Plugin Runtime:** **QuickJS (`rquickjs`)** with strict `plugin.toml` capability sandboxing (`net_hosts`, Keyring secrets, memory/time caps) — consistent with `XC-Circuit`; optional WASM Component Model support deferred to a later phase.
3. **Public-Clean External Stores Policy:** XCVoxel is a **public open-source launcher** and ships **zero hardcoded private or personal services**. Private/self-hosted stores are added exclusively by users at runtime via generic, open mechanisms (`xcstore-v1`, Modrinth-compatible endpoints with optional Bearer/OAuth/API-Key auth, or `.xcvplugin` adapters).
4. **License & API Key Strategy:** **GPL-3.0-only** public repository. Use runtime/compile-time overrides for Microsoft MSA Client ID and CurseForge API key during development, and submit official XCVoxel approvals (`aka.ms/mce-reviewappid` and CurseForge Studio API) early in Phase 1 ahead of public releases.
