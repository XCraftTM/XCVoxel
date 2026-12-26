// Types for XCVoxel plugins, API version 1. Documentation: docs/specs/plugin-api.md
//
// Plugins are plain JavaScript modules. To get completion in an editor, put this at the top of
// index.js:   /// <reference path="path/to/xcvoxel-plugin.d.ts" />
// or write TypeScript and compile it to a single index.js yourself.

declare global {
  /** Everything a plugin can reach. There are no files, processes, timers or other globals. */
  const xc: {
    readonly apiVersion: 1;
    readonly http: {
      /** Only works for servers in `permissions.net_hosts`. Rejects if there is no answer. */
      fetch(url: string, options?: RequestOptions): Promise<Response>;
      /** Like `fetch`, but parses the answer and rejects if the status is not 2xx. */
      getJson<T = any>(url: string, options?: RequestOptions): Promise<T>;
    };
    readonly crypto: {
      sha1(text: string): string;
      sha256(text: string): string;
      sha512(text: string): string;
      base64Encode(text: string): string;
      base64Decode(text: string): string;
    };
    readonly settings: {
      /** Value of a setting from plugin.toml, or its default. */
      get(key: string): string | null;
      /**
       * A placeholder for a secret, or null if the user has not entered one. Put it into a
       * header, address or body; XCVoxel fills in the real value when it sends the request.
       */
      secret(key: string): string | null;
    };
    /** Writes to XCVoxel's log. */
    log(...parts: unknown[]): void;
  };
}

export interface RequestOptions {
  method?: "GET" | "HEAD" | "POST" | "PUT" | "PATCH" | "DELETE";
  /** Added to the address. Lists are repeated, null and undefined are left out. */
  query?: Record<string, string | number | boolean | null | undefined | (string | number)[]>;
  headers?: Record<string, string>;
  /** Objects are sent as JSON. */
  body?: string | object;
}

export interface Response {
  readonly status: number;
  readonly ok: boolean;
  /** Names are lower case. */
  readonly headers: Readonly<Record<string, string>>;
  text(): string;
  json<T = any>(): T;
}

export type ContentType =
  | "mod" | "modpack" | "resourcepack" | "shader" | "datapack" | "world" | "plugin";
export type Loader =
  | "fabric" | "quilt" | "forge" | "neoforge" | "liteloader"
  | "legacy_fabric" | "babric" | "ornithe";

// ---- Stores (`kind = ["store"]`) -------------------------------------------------------------

export interface SearchQuery {
  text: string;
  type: ContentType;
  sort: "relevance" | "downloads" | "follows" | "updated" | "newest";
  /** "asc" if the user turned the order around. */
  order: "asc" | "desc";
  offset: number;
  limit: number;
  /** Any of these is fine. Empty if it does not matter. */
  mcVersions: string[];
  /** Any of these is fine. Empty if it does not matter. */
  loaders: Loader[];
  /** Ids from `categories`. All have to match. */
  categories: string[];
}

export interface Project {
  id: string;
  type: ContentType;
  title: string;
  slug?: string;
  summary?: string;
  author?: string;
  iconUrl?: string;
  downloads?: number;
  /** RFC 3339, such as 2026-01-31T12:00:00Z. */
  published?: string;
  updated?: string;
  categories?: string[];
}

export interface ProjectDetails extends Project {
  creators?: { name: string; role?: string; pictureUrl?: string; pageUrl?: string }[];
  /** Markdown. */
  body?: string;
  gallery?: { url: string; thumbnailUrl?: string; title?: string }[];
  links?: {
    page?: string; source?: string; issues?: string;
    wiki?: string; discord?: string; donate?: string;
  };
  license?: string;
  mcVersions?: string[];
  loaders?: Loader[];
}

export interface VersionFilter {
  type: ContentType;
  mcVersion: string | null;
  loaders: Loader[];
}

export interface Version {
  id: string;
  /** Needed in the answers of `identify` and `updates`. */
  projectId?: string;
  name: string;
  channel?: "release" | "beta" | "alpha";
  /** Empty if the store does not know. */
  mcVersions?: string[];
  loaders?: Loader[];
  published?: string;
  downloads?: number;
  /** Markdown. */
  changelog?: string;
  /** The main file comes first. */
  files: VersionFile[];
  dependencies?: Dependency[];
}

export interface VersionFile {
  name: string;
  /** Has to be on a server from `permissions.net_hosts`. */
  url: string;
  size?: number;
  /** sha256 or sha512 is required. XCVoxel refuses files that do not match. */
  hashes: { sha256?: string; sha512?: string; sha1?: string };
  /** Sent with the download. May contain `xc.settings.secret(...)`. */
  headers?: Record<string, string>;
}

export interface Dependency {
  /** Id of another store, such as "modrinth". Leave out for this store. */
  store?: string;
  projectId?: string;
  versionId?: string;
  kind: "required" | "optional" | "incompatible" | "embedded";
}

export interface HashQuery {
  algorithm: "sha512";
  hashes: string[];
}

type Awaitable<T> = T | Promise<T>;

/** What a store plugin exports. `search`, `project` and `versions` are required. */
export interface StorePlugin {
  search(query: SearchQuery): Awaitable<{ items: Project[]; total: number }>;
  /** `id` can also be a slug. */
  project(id: string): Awaitable<ProjectDetails>;
  versions(projectId: string, filter: VersionFilter): Awaitable<{ versions: Version[] }>;
  categories?(type: ContentType): Awaitable<{ categories: { id: string; name: string }[] }>;
  /** Needs the capability "identify". Keys are hashes from the query. */
  identify?(query: HashQuery): Awaitable<{ versions: Record<string, Version> }>;
  /** Needs the capability "updates". The newest fitting version for each file. */
  updates?(query: HashQuery & VersionFilter): Awaitable<{ versions: Record<string, Version> }>;
}

// ---- Events (`kind = ["events"]`) ------------------------------------------------------------

export interface GameInfo {
  instanceName: string;
  mcVersion: string;
  loader: Loader | "vanilla";
}

/** What an event plugin exports. All functions are optional. */
export interface EventPlugin {
  gameStarted?(game: GameInfo): Awaitable<void>;
  gameStopped?(game: GameInfo & { seconds: number; crashed: boolean }): Awaitable<void>;
}
