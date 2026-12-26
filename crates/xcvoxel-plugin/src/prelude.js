// Builds the `xc` object every plugin sees on top of a few functions from Rust.
((host) => {
  "use strict";
  const { JSON, Object, String, Error, encodeURIComponent } = globalThis;

  const withQuery = (url, query) => {
    const parts = [];
    for (const [key, value] of Object.entries(query ?? {})) {
      for (const item of Array.isArray(value) ? value : [value]) {
        if (item !== undefined && item !== null) {
          parts.push(`${encodeURIComponent(key)}=${encodeURIComponent(String(item))}`);
        }
      }
    }
    if (parts.length === 0) return url;
    return url + (url.includes("?") ? "&" : "?") + parts.join("&");
  };

  const fetch = async (url, options = {}) => {
    const headers = { ...options.headers };
    let body = options.body;
    if (body !== undefined && typeof body !== "string") {
      body = JSON.stringify(body);
      headers["content-type"] ??= "application/json";
    }
    const answer = JSON.parse(
      await host.fetch(
        JSON.stringify({
          url: withQuery(String(url), options.query),
          method: options.method ?? "GET",
          headers,
          body,
        }),
      ),
    );
    if (answer.error !== undefined) throw new Error(answer.error);
    return Object.freeze({
      status: answer.status,
      ok: answer.status >= 200 && answer.status < 300,
      headers: answer.headers,
      text: () => answer.body,
      json: () => JSON.parse(answer.body),
    });
  };

  const hash = (algorithm) => (text) => host.hash(algorithm, String(text));

  globalThis.xc = Object.freeze({
    apiVersion: 1,
    http: Object.freeze({
      fetch,
      async getJson(url, options) {
        const answer = await fetch(url, options);
        if (!answer.ok) throw new Error(`HTTP ${answer.status} from ${url}`);
        return answer.json();
      },
    }),
    crypto: Object.freeze({
      sha1: hash("sha1"),
      sha256: hash("sha256"),
      sha512: hash("sha512"),
      base64Encode: (text) => host.base64Encode(String(text)),
      base64Decode: (text) => host.base64Decode(String(text)),
    }),
    settings: Object.freeze({
      get: (key) => host.setting(String(key)) ?? null,
      secret: (key) => {
        const placeholder = host.secret(String(key));
        return placeholder === undefined ? null : placeholder;
      },
    }),
    log: (...parts) =>
      host.log(parts.map((p) => (typeof p === "string" ? p : JSON.stringify(p))).join(" ")),
  });
})
