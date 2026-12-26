# xcstore-v1

An open protocol for mod stores anyone can host. The simplest store is two JSON files on a static web server. Users add it by pasting its address.

All names are written in camelCase. Fields marked with `?` are optional and may also be `null`. Times are RFC 3339. Unknown fields are ignored.

## Manifest: `xcstore.json`

XCVoxel looks for it at the pasted address, at `<address>/xcstore.json` and at the root of the server.

```json
{
  "specVersion": 1,
  "id": "example-store",
  "name": "Example Mod Registry",
  "description": "Mods for our server",
  "iconUrl": "icon.png",
  "accentColor": "#00E5FF",
  "mode": "static",
  "staticCatalogUrl": "catalog.json",
  "contentTypes": ["mod", "modpack", "resourcepack"]
}
```

| Field | Meaning |
| :--- | :--- |
| `specVersion` | Always `1` |
| `id` | Letters, digits, `-`, `_` and `.`, at most 64. Should never change |
| `name` | Shown to users |
| `description?`, `iconUrl?`, `accentColor?` | Appearance. The color is `#RRGGBB` |
| `mode` | `static` or `dynamic` |
| `staticCatalogUrl` | The catalog, for `static` |
| `apiBase` | Base address of the API, for `dynamic` |
| `auth?` | See [Sign-in](#sign-in) |
| `publicKeyEd25519?` | See [Signatures](#signatures) |
| `capabilities?` | For `dynamic`: `hash_sha512` if `/hashes/lookup` exists, `updates` if `/updates` exists |
| `contentTypes?` | `mod`, `modpack`, `resourcepack`, `shader`, `datapack`, `world`, `plugin`. Without it: `mod` and `modpack` |

Addresses may be relative to the manifest, or in a catalog, relative to the catalog.

## Static stores

`catalog.json` contains everything. XCVoxel searches and filters it itself. It asks for changes with `ETag` and `If-None-Match`, which nearly every web server supports. The limit is 64 MB.

```json
{
  "projects": [
    {
      "id": "hello-mod",
      "slug": "hello-mod",
      "type": "mod",
      "title": "Hello Mod",
      "summary": "Says hello",
      "author": "Ann",
      "iconUrl": "icons/hello.png",
      "categories": ["utility"],
      "body": "# Hello\nA longer text in Markdown.",
      "links": { "source": "https://example.org/hello" },
      "versions": [
        {
          "id": "hello-1.2.0",
          "name": "1.2.0",
          "channel": "release",
          "mcVersions": ["26.4"],
          "loaders": ["fabric", "quilt"],
          "published": "2026-12-01T12:00:00Z",
          "changelog": "- First version",
          "files": [
            {
              "name": "hello-1.2.0.jar",
              "url": "files/hello-1.2.0.jar",
              "size": 12345,
              "hashes": { "sha512": "…" }
            }
          ],
          "dependencies": [
            { "store": "modrinth", "projectId": "P7dR8mSH", "kind": "required" }
          ]
        }
      ]
    }
  ]
}
```

### Project

`id`, `type`, `title`, `slug?`, `summary?`, `author?`, `iconUrl?`, `downloads?`, `published?`, `updated?`, `categories?`, `creators?` (`[{ name, role?, pictureUrl?, pageUrl? }]`), `body?` (Markdown), `gallery?` (`[{ url, thumbnailUrl?, title? }]`), `links?` (`page`, `source`, `issues`, `wiki`, `discord`, `donate`), `license?`, `mcVersions?`, `loaders?`, and only in catalogs `versions`.

### Version

| Field | Meaning |
| :--- | :--- |
| `id` | Unique within the project |
| `projectId?` | Required in the answers of `/hashes/lookup` and `/updates` |
| `name` | Version number as shown to users |
| `channel?` | `release` (default), `beta` or `alpha` |
| `mcVersions?` | Exact Minecraft versions. Empty means any |
| `loaders?` | `fabric`, `quilt`, `forge`, `neoforge`, `liteloader`, `legacy_fabric`, `babric`, `ornithe`. Empty means any |
| `published?`, `downloads?`, `changelog?` | The newest `published` counts as the latest version |
| `files` | The main file first. **Every file needs `sha256` or `sha512`**; `sha1` may be added |
| `dependencies?` | `kind` is `required`, `optional`, `incompatible` or `embedded`. `store` names another store by its id; without it, the project is in this store |

Modpacks are projects of the type `modpack` whose main file is any pack XCVoxel can import, such as `.mrpack` or `.xcvpack`.

## Dynamic stores

A server with these endpoints below `apiBase`. Answers are JSON.

| Request | Answer |
| :--- | :--- |
| `GET /search?q&type&sort&order&offset&limit&mcVersion&loader&category` | `{ "items": [Project], "total": 123 }` |
| `GET /projects/{id or slug}` | `Project` |
| `GET /projects/{id}/versions?type&mcVersion&loader` | `{ "versions": [Version] }` |
| `GET /categories?type` (may be missing) | `{ "categories": [{ "id": "utility", "name": "Utility" }] }` |
| `POST /hashes/lookup` | `{ "versions": { "<hash>": Version } }` |
| `POST /updates` | `{ "versions": { "<hash>": Version } }` |

- `sort` is `relevance`, `downloads`, `follows`, `updated` or `newest`. `order` is `desc`, or `asc` if the user turned it around. Use the closest one you have.
- `mcVersion`, `loader` and `category` can appear more than once in a search. Any of the versions and loaders, and all of the categories, have to match.
- The body of `/hashes/lookup` is `{ "algorithm": "sha512", "hashes": ["…"] }`. `/updates` also gets `type`, `mcVersion` and `loaders`, and answers with the newest fitting version for each known file.
- Leave unknown hashes out. Unknown projects are answered with status 404.
- Status 401 or 403 means that the token is missing or wrong.

## Sign-in

```json
"auth": { "type": "bearer_optional", "loginUrl": "https://example.org/token" }
```

| `type` | Sent with each request |
| :--- | :--- |
| `none` | Nothing |
| `bearer`, `bearer_optional` | `Authorization: Bearer <token>` |
| `header`, `header_optional` | `<header>: <token>`, with the name from `header` (default `X-Api-Key`) |

Users get their token from the page in `loginUrl` and paste it. XCVoxel saves it in the system's keyring and only sends it to the store's own server, never to other servers that files or redirects lead to.

## Signatures

With `publicKeyEd25519` (32 bytes, base64), the manifest and the catalog have to be signed. The signature is in a file with `.sig` appended to the address, such as `catalog.json.sig`, as base64 of the 64 bytes. It covers the exact bytes of the signed file.

The key is remembered when the user adds the store. If somebody takes over the web server later, they cannot change the catalog without the private key.

## Rules

- HTTPS is required. Plain HTTP only works for `localhost`, and for addresses in the local network if the user typed `http://` when adding the store.
- Files may be on other servers, but only with HTTPS.
- XCVoxel refuses files whose checksum does not match.
