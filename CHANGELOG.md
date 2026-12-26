# Changelog

All notable changes to XCVoxel. Versions follow [Semantic Versioning](https://semver.org).

## Unreleased

The first version.

### Play
- Instances in categories, sorted by drag and drop, with icons and backgrounds from Minecraft or your own pictures, notes and playtime.
- Shortcuts on the desktop, in the Start menu or anywhere else start a game directly, also right into a world or onto a server.
- Fabric, Quilt, NeoForge, Forge, LiteLoader, Cleanroom, Legacy Fabric, Babric and Ornithe, from the oldest Minecraft versions to 26.x.
- The right Java version is installed automatically, or you choose one for each range of Minecraft versions. Memory, arguments, window, log, commands, environment and more can be set for all games, and for single instances.
- The parts of an instance can be changed freely: Minecraft, LWJGL and the mod loader, OptiFine, LiteLoader next to Forge, JARs inside Minecraft's own, Java agents, and components in Prism's format.
- Skins, sounds and servers work again in versions before 1.7.6, with LegacyFix.
- What was loaded before also starts without the internet, and everything that needs it says so.
- Vulkan or OpenGL for each instance with Minecraft 26.x.
- Sync groups share options and server lists between instances.
- Closing the launcher does not end the game, and its playtime still counts. Running games show how long they have been running.
- A diagnosis for every log and crash report: what went wrong and how to fix it, which mods are behind it and why, what changed since the last game without a crash, and all warnings and errors in groups.
- Logs that can be searched and filtered, with long lines broken if you like, and shared on mclo.gs without private details.
- A search for the mod behind a problem, which switches a part of the mods off for each start of the game until it is found.
- When you played in the last 7 days, 30 days or 12 months, for all instances and for single ones.

### Content
- Mods, modpacks, resource packs, shaders, data packs and worlds from Modrinth, CurseForge, FTB, ATLauncher, Technic and GitHub, in one search or one by one.
- Filters for versions, loaders, categories, licenses and more, which can also leave things out.
- Several projects or updates at once, with a look at everything that comes along before it is installed. A click anywhere on an entry marks it, and so do Space and Enter after the arrow keys led there.
- Pages of projects with their facts: compatibility, links, creators, dependencies, activity on GitHub or Codeberg, and the security check of Modgrade.
- After an update, the version from before is one click away. It is not offered as an update again.
- Dependencies are installed along, conflicts and missing mods are reported, and versions can be pinned.
- Files added by hand are recognized and updated like all others, and so are those that came from another launcher.
- Resource packs and data packs show which Minecraft versions they are made for, and warn if that is not yours.
- Files that CurseForge only hands out in the browser are picked up from the download folder.
- Import from Prism Launcher, MultiMC, the Modrinth App, the CurseForge App, Mojang's launcher and from `.mrpack`, CurseForge, Prism, packwiz and `.xcvpack` files. Export to all of them but CurseForge.
- Worlds with backups, copies and data packs, and servers with their status.
- Screenshots in groups by day, month or year, with a search, filters and sorting. A wider window shows more of them.

### Stores and plugins
- Stores of your own with the open format [`xcstore-v1`](docs/specs/xcstore-v1.md), from a single file on a web server to a whole service, optionally signed. Servers with the API of Modrinth work, too.
- [Plugins](docs/specs/plugin-api.md) in a sandbox for stores with another API, for reactions to games, and for themes and translations.
- Links on the websites of Modrinth and CurseForge can open in XCVoxel.

### Accounts
- A short setup for language, theme and sign-in at the first start.
- Sign-in with Microsoft, also on the phone with a QR code, and several accounts. A game only starts with an account that owns Minecraft: Java Edition.
- Skins with a 3D preview and a collection, and capes.

### Launcher
- Back and Forward like in a browser, also with the side buttons of the mouse.
- A right click anywhere on an entry opens the same menu as its three dots, and the middle mouse button scrolls every list like in a browser. The mouse wheel scrolls smoothly.
- Several instances can be selected at once to move, pin or delete them.
- Pages, tabs, tiles and pictures move gently to their place. The settings reduce that to fading, or turn it off.
- What a store said the last time is there at once and gets updated in the background, and pages of projects load while the mouse rests on them. Where nothing is known yet, an outline shows what is about to appear. Downloads show their progress as a ring in the side bar, and the list of them opens from there.
- Three themes, three sizes, English and German. Everything can be reached with the keyboard, `Ctrl+K` finds anything, and the shortcuts can be changed.
- AI assistants can look after your instances over the Model Context Protocol. The settings connect Claude, Claude Code, Codex, GitHub Copilot, Cursor, Antigravity and Windsurf with a switch, and the window shows at once what they change.
- Command line `xcvoxel-cli` for terminals and scripts.
- Updates itself after asking. Every release is signed.
- Files that several instances use take up space only once, and downloads nobody needs any more are deleted. The cache of the stores can be cleared in the settings.
- Deleted worlds, mods, screenshots and folders of instances go to the recycle bin. Where there is none, as on many USB sticks, XCVoxel asks before they are gone for good.
- For Windows, macOS and Linux, on Intel, AMD and ARM: installer, portable ZIP, DMG, AppImage, Flatpak, `.deb` and `.rpm`.
- Portable mode, no ads, no telemetry.
