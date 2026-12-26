# Third-party notices

XCVoxel is licensed under the [GNU General Public License v3.0](LICENSE) (`GPL-3.0-only`). It contains these parts by others.

## Icons of instances and mod loaders (`assets/icons/instances/`)

- `grass`, `fabricmc`, `neoforged` and `quiltmc` are from [Prism Launcher](https://github.com/PrismLauncher/PrismLauncher) (`launcher/resources/multimc/scalable/instances/`), GPL-3.0-only. Only the size attributes were changed.
  - The NeoForged logo is by Ridanisaurus and NeoForged, also under CC BY 4.0.
  - The Quilt logo is by QuiltMC, CC0 1.0.
- `forge` and `liteloader` were drawn for XCVoxel, GPL-3.0-only.

## Interface

- Line icons: [Lucide](https://lucide.dev), ISC License.
- Fonts in `assets/fonts/`: Inter and JetBrains Mono, SIL Open Font License 1.1. The license texts are next to the files.
- `assets/brand/` and the block textures (`crates/xcvoxel-ui/src/plates.rs`) were made for XCVoxel, GPL-3.0-only.

## Installer for Windows

- `packaging/windows/installer.nsi` is based on the template of [cargo-packager](https://github.com/crabnebula-dev/cargo-packager), MIT or Apache-2.0.

## Libraries

The licenses of all Rust libraries are in the file `LICENSES.txt` of every package. The launcher shows them under *Settings → About*. `cargo xtask licenses <file>` writes the list.

## Not included

XCVoxel downloads these when they are needed. They are not part of the source code or the packages:

- Minecraft and its original skins, from the servers of Mojang. Icons and backgrounds with the game's items and blocks are drawn on the computer of the user, from the user's own copy of the game.
- The mod loaders, from the servers of their projects. Forge and NeoForge are set up with their own installers. Forge asks users to [support the project](https://www.patreon.com/LexManos).
- Old libraries for Forge before Minecraft 1.6 and metadata of rare loaders, from Prism Launcher.
- [LegacyFix](https://github.com/betacraftuk/legacyfix) by Betacraft (GPL-3.0), if a user turns on the repairs for old versions.
- The icons of the stores, from their own websites. They are trademarks of their owners and only show which store is meant.
- Java, from Mojang or [Eclipse Adoptium](https://adoptium.net).

OptiFine is never downloaded. XCVoxel only sets up the file that users got from its website themselves.

Minecraft is a trademark of Mojang Synergies AB. XCVoxel is not an official Minecraft product, and not approved by or associated with Mojang or Microsoft.
