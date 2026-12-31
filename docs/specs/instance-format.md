# Instances and `.xcvpack` files

How XCVoxel keeps instances on disk, and the format it uses to share them. All text files are UTF-8, paths in them use `/`, and XCVoxel replaces files as a whole, so they are never half written.

## The data folder

| System | Default |
| :--- | :--- |
| Windows | `%LOCALAPPDATA%\xcrafttm\XCVoxel\data` |
| Linux | `~/.local/share/xcvoxel` |
| macOS | `~/Library/Application Support/dev.xcrafttm.XCVoxel` |

A file called `portable.txt` next to the program makes it portable: everything stays in the folder `data` beside it. The variable `XCVOXEL_DATA_DIR` overrules both.

```text
config.toml          settings of the launcher (`config.toml.broken` if they could not be read)
xcvoxel.db           library, categories, playtime, stores (SQLite)
accounts.json        names and ids of accounts, never tokens
instances/           one folder per instance, see below
assets/ libraries/   files of the game, shared by all instances
runtimes/            Java, installed by XCVoxel
icons/ skins/        images the user added
themes/ locales/     themes and translations the user added
plugins/             installed plugins
sync/<group>/        options.txt and servers.dat of a sync group
cache/               can be deleted at any time; answers of stores are in `http.db`
```

Tokens, passwords and API keys are only in the keyring of the system.

## An instance

The folder's name comes from the instance's name when it was made, and does not change later. Name, icon, category, Minecraft version, mod loader and playtime are in `xcvoxel.db`.

```text
instances/better-mc-1a2b/
├── instance.toml        settings of this instance
├── minecraft/           the game folder: mods, config, saves, …
├── .index/              where the content came from
│   ├── mods/ resourcepacks/ shaderpacks/ datapacks/
│   ├── previous/        versions from before an update, in folders like above
│   ├── pack.json        files the modpack brought, with their SHA-1
│   ├── last-good.json   mods of the last game without a crash
│   ├── culprit.json     a search for the mod behind a problem that is not finished
│   └── manual.json      files that have to be downloaded in the browser
├── patches/             components the user added
├── jarmods/             their JARs that are merged into the client's
├── libraries/           their other JARs: libraries, agents, a client of its own
├── shortcut-*.ico       icons of its shortcuts, .png on Linux
└── natives/ bin/ home/  made at each start
```

Everything but `minecraft/` is optional. `instances/.unfinished/` belongs to installations that are running right now.

### `instance.toml`

Each table below `game` is a group of options. The instance follows the launcher in the groups that are missing. `config.toml` has the same tables with the values of the launcher.

```toml
notes = "Server of the club"
lwjgl_version = "3.3.6"           # instead of the version Minecraft brings
sync_group = "survival"           # shares options and servers with others of the same name
dev_project = "D:/code/my-mod"    # Gradle project whose newest JAR is copied to mods/

[game.java]
path = "C:/Java/jdk-21/bin/java.exe"   # missing: the one that fits
any_version = false               # start even if this Java does not fit

[game.memory]
min_mb = 512
max_mb = 6144
warn = true                       # say so when less memory is free

[game.arguments]
preset = "generational_zgc"       # generational_zgc, g1_gc_balanced, low_ram, manual
java = "-Dexample=1"
game = ""

[game.window]
mode = "windowed"                 # windowed, maximized, fullscreen
width = 1280                      # missing: left to the game
height = 720
hide_launcher = false
quit_launcher = false

[game.log]                        # when the page with the log opens and closes
open_on_start = false
open_on_crash = true
close_on_quit = false

[game.tweaks]
old_versions = false              # LegacyFix for versions before 1.7.6
glfw = "D:/libs/glfw.dll"         # also openal and sdl; missing: Minecraft's own

[game.commands]                   # empty for none
pre_launch = ""
wrapper = ""
post_exit = ""

[game.linux]
gamemode = false
mangohud = false
dedicated_gpu = false
native_wayland = false

[game.env]
__GL_THREADED_OPTIMIZATIONS = "1"

[pack]                            # the modpack it was made from
store_id = "modrinth"
project_id = "1KVo5zza"
version_id = "abc123"
name = "Fabulously Optimized"
version = "12.0"

[[patch]]                         # used in this order
file = "custom.jarmod.0123456789abcdef.json"
name = "OptiFine"
enabled = true
```

### `patches`

Components in the format of Prism Launcher and MultiMC (`formatVersion` 1). They can add libraries, arguments, tweakers, Java agents (`+agents`) and JARs inside the client's (`jarMods`), or bring a client of their own (`mainJar`). JARs with `"MMC-hint": "local"` lie in the folders of the instance.

A file with the name of a published part takes its place instead of being added at the end: `net.minecraft.json`, `org.lwjgl3.json` or `org.lwjgl.json`, and for the mod loader for example `net.fabricmc.fabric-loader.json` or `net.minecraftforge.json`.

### `.index`

One file for each mod, resource pack, shader and data pack that came from a store, named `<file name>.xcv.toml`. A file that is switched off is called `<file name>.disabled` in the game folder and keeps its entry.

The files are valid [packwiz](https://packwiz.infra.link/) metadata. The table `[xcvoxel]` holds what packwiz has no place for.

```toml
name = "Sodium"
filename = "sodium-fabric-0.8.15+mc1.21.1.jar"
side = "both"

[download]
url = "https://cdn.modrinth.com/data/…"   # missing if the download needs a sign-in
hash-format = "sha512"
hash = "376b56e6…"

[update.modrinth]
mod-id = "AANobbMI"
version = "PBs6hru1"

[xcvoxel]
store = "modrinth"
project = "AANobbMI"
version = "PBs6hru1"
version_name = "0.8.15"
pinned = false        # never offer updates
dependency = false    # only installed because another mod needs it
rejected = "x7Yk29Qa" # version the user went back from, which is not offered again

[xcvoxel.hashes]
sha512 = "376b56e6…"
```

`previous/` holds the file from before the last update with its entry, one for each project. `culprit.json` lists the mods that were on when the search began, so all of them can be switched on again at its end.

## `.xcvpack`

Like `.mrpack`, but the files may come from any store, also from stores users added themselves. It is a ZIP archive:

```text
xcvpack.json
icon.png                          optional
overrides/                        copied into the game folder
instance/patches/                 copied next to it
instance/jarmods/
instance/libraries/
```

Anything else in `instance/` is ignored.

```json
{
  "formatVersion": 1,
  "name": "Our Server",
  "version": "1.4.0",
  "summary": "Mods for our server",
  "mcVersion": "1.21.1",
  "loader": "fabric",
  "loaderVersion": "0.16.9",
  "settings": {
    "memoryMb": 6144,
    "jvmPreset": "generational_zgc",
    "lwjglVersion": null,
    "patches": []
  },
  "stores": [
    { "id": "modrinth", "name": "Modrinth" },
    { "id": "ext.example", "name": "Example Store", "url": "https://example.org/xcstore.json" }
  ],
  "files": [
    {
      "path": "mods/sodium.jar",
      "title": "Sodium",
      "urls": ["https://cdn.modrinth.com/data/…"],
      "hashes": { "sha512": "376b56e6…" },
      "size": 1048576,
      "origin": { "store": "modrinth", "project": "AANobbMI", "version": "PBs6hru1" },
      "optional": false
    }
  ]
}
```

| Field | Meaning |
| :--- | :--- |
| `formatVersion` | Has to be `1`. Other versions are refused |
| `loader` | `vanilla`, `fabric`, `quilt`, `neoforge`, `forge`, `liteloader`, `cleanroom`, `legacy_fabric`, `babric` or `ornithe` |
| `loaderVersion` | Missing for the recommended one |
| `settings.patches` | Entries like `[[patch]]` in `instance.toml` |
| `stores` | Stores the files refer to. If one is missing, users learn its name and address |
| `files[].path` | Below the game folder. Paths that lead out of it are refused |
| `files[].urls` | Only HTTPS. Without an address, the store in `origin` is asked for the file |
| `files[].hashes` | At least one of `sha512`, `sha256`, `sha1`, `md5`. Files that do not match are refused |
| `files[].optional` | Users can leave the file out. It is then installed switched off |

Settings that depend on a computer, commands and secrets are never exported, and never taken over from a pack.
