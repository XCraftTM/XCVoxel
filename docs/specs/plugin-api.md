# Plugin API, version 1

A plugin adds a store with its own API, reacts to games, or brings themes and translations. It is a folder, or a ZIP file with the extension `.xcvplugin`, with this content:

```text
plugin.toml        what the plugin is and what it may do
index.js           the program (not needed for themes and translations)
themes/*.toml      themes, for kind "theme"
locales/*.toml     translations, for kind "locale"
```

Types for editors are in [`sdk/xcvoxel-plugin.d.ts`](../../sdk/xcvoxel-plugin.d.ts). Two working examples are in [`plugins/`](../../plugins).

## plugin.toml

```toml
id = "community.example-store"      # a-z, 0-9, dots, dashes, underscores; also the folder's name
name = "Example Mod Store"
version = "1.0.0"
api_version = 1
description = "Mods from example.net"
authors = ["Somebody"]
homepage = "https://example.net"
entry = "index.js"
kind = ["store"]                    # store, events, theme, locale

[permissions]
net_hosts = ["api.example.net", "*.cdn.example.net"]
secrets = ["api_token"]

[store]
name = "Example"                    # defaults to the plugin's name
accent_color = "#00E5FF"
content_types = ["mod", "resourcepack"]
capabilities = ["identify", "updates"]

[[settings]]
key = "api_token"
label = "API token"
description = "From your profile on example.net"
kind = "secret"                     # text, secret, toggle, choice (with options = [...])
required = false
```

Unknown keys are errors, so typing mistakes are noticed.

## What a plugin may do

Plugins run in QuickJS. There are no files, no processes, no timers, no `import` of other modules, and no network except `xc.http`. All limits are enforced outside the plugin:

- **Servers:** requests, redirects, images (also those in descriptions) and downloads only work for hosts in `net_hosts`. `*.example.net` covers all subdomains, but not `example.net` itself. HTTPS is required, except for `localhost`.
- **Secrets:** `xc.settings.secret("api_token")` returns a placeholder. XCVoxel puts the real value in while sending the request, and only to the listed servers. Secrets are saved in the system's keyring.
- **Files:** a plugin only names links and checksums. XCVoxel downloads the files, checks them and decides where they go.
- **Time and memory:** 10 seconds for each call, including the network, and 64 MB of memory. A plugin that goes beyond that is stopped and starts over with the next call. Variables are kept between calls, but nothing should depend on that.
- **Approval:** the user sees the servers and secrets before installing. If a new version asks for more, it does not run until the user has agreed again.

## Stores

`index.js` exports `search`, `project` and `versions`, and optionally `categories`, `identify` and `updates`. They may be `async`. The answers have the same shape as those of a server that speaks [`xcstore-v1`](xcstore-v1.md); the exact types are in the SDK.

```js
const API = "https://api.example.net";

export async function search({ text, type, offset, limit, mcVersions }) {
  const found = await xc.http.getJson(`${API}/mods`, {
    query: { q: text, skip: offset, take: limit, game: mcVersions },
    headers: { Authorization: `Bearer ${xc.settings.secret("api_token")}` },
  });
  return {
    total: found.count,
    items: found.mods.map((mod) => ({ id: String(mod.id), type, title: mod.name })),
  };
}
```

If something goes wrong, throw an `Error`. Its message is shown to the user.

`identify` and `updates` are only called if they are listed in `capabilities`. With them, XCVoxel recognizes files the user added by hand, and checks many mods for updates with one request.

## Events

A plugin of the kind `events` can export `gameStarted(game)` and `gameStopped(game)`. Results are ignored; errors go to the log and never keep a game from starting. If XCVoxel ends together with the game, `gameStopped` has 3 seconds instead of 10.

## Themes and translations

Files in `themes/` have the same format as those in [`themes/`](../../themes), files in `locales/` the same as those in [`locales/`](../../locales). Texts that are missing in a translation are shown in English.

## Trying it out

In **Stores**, choose **Add plugin** and pick the folder. After changing the files, add the folder again. `xc.log(...)` writes to XCVoxel's log.
