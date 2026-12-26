# XCVoxel

An open-source launcher for Minecraft: Java Edition, written in Rust. Easy to use like the Modrinth App, with the depth of Prism Launcher, and open for stores of your own.

**NOT AN OFFICIAL MINECRAFT PRODUCT. NOT APPROVED BY OR ASSOCIATED WITH MOJANG OR MICROSOFT.**

![Library with instances in categories](docs/images/library.png)

## What it does

- **Instances** with their own mods, worlds and settings, sorted into categories by drag and drop. All common mod loaders: Fabric, Quilt, NeoForge, Forge, LiteLoader, Cleanroom, Legacy Fabric, Babric and Ornithe.
- **Old and new versions** of Minecraft, up to 26.x. The right Java is installed automatically, and the graphics API (Vulkan or OpenGL) can be chosen for each instance.
- **Every option you need,** for all games or a single instance: Java, memory, arguments, window, commands, environment. The parts of an instance can be changed freely, down to OptiFine or a JAR inside Minecraft's own.
- **Mods, modpacks, resource packs, shaders and data packs** from Modrinth, CurseForge, FTB, ATLauncher, Technic and GitHub, searched at the same time. Pick several at once, see what comes along, and install them with one click. Conflicts are reported, and updates work the same way.
- **Your own stores:** paste an address, and mods of your server or community show up next to those of the big stores. A single file on a web server is enough ([xcstore-v1](docs/specs/xcstore-v1.md)). Stores with another API are added with [plugins](docs/specs/plugin-api.md) that run in a sandbox.
- **Moving over:** imports instances from Prism Launcher, MultiMC, the Modrinth App, the CurseForge App and Mojang's launcher, and modpacks as `.mrpack`, CurseForge ZIP, Prism ZIP, packwiz and `.xcvpack`. All of these but CurseForge ZIP can be exported, too.
- **Worlds, servers, screenshots:** back up and copy worlds, see who is online, and join either of them directly, even from a shortcut on the desktop. Screenshots are sorted into groups by day, month or year.
- **When something breaks:** every log and crash report gets a diagnosis with the cause, the fix, and the mods behind it. If nothing points to a mod, XCVoxel finds it by switching off a part of them at a time. An update that went wrong is taken back with one click. Logs are cleaned of names and tokens before they are shared.
- **Skins and capes** with a 3D preview.
- **AI assistants** such as Claude, Codex and Copilot can look after your instances, and a command line does it for scripts.
- **Works offline:** what was loaded before starts without the internet.
- No ads, no telemetry.

The interface is available in English and German, with three themes and three sizes.

![Search for mods with filters](docs/images/discover.png)

![Mods of an instance, with switches and updates](docs/images/content.png)

## Your account

To play, sign in with a Microsoft account that owns Minecraft: Java Edition. XCVoxel asks Mojang's services for that before a game can start. There are no offline or guest accounts.

- You enter your password on Microsoft's own page. XCVoxel never sees it.
- The sign-in goes straight to Microsoft, Xbox Live and Mojang, without a server in between. The developer gets no data about you.
- Tokens are kept in the keyring of your system, never in files or logs. Removing the account in the settings deletes them.
- When you have no internet, you can go on playing with the account that was checked before.
- The game itself is downloaded from Mojang's servers. XCVoxel does not contain or pass on any part of it.

## Install

Packages for Windows, Linux and macOS will be on the [releases page](https://github.com/XCraftTM/XCVoxel/releases) once the first version is out. Until then, build it yourself with [Rust](https://rustup.rs) 1.100 or newer:

```bash
git clone https://github.com/XCraftTM/XCVoxel
cd XCVoxel
cargo run --release -p xcvoxel-ui
```

Linux also needs the development packages listed in [`ci.yml`](.github/workflows/ci.yml).

An empty file called `portable.txt` next to the program keeps all data in a folder beside it.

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

- Problems and ideas: [issues](https://github.com/XCraftTM/XCVoxel/issues)
- Everything else, also reports about security: [erikselesnev31@gmail.com](mailto:erikselesnev31@gmail.com)
