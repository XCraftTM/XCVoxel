// A store on top of a Maven repository. Shows settings and how to work without a JSON API.
// Types: sdk/xcvoxel-plugin.d.ts

const REPOSITORY = "https://maven.fabricmc.net";

const ARTIFACTS = {
  "fabric-api": {
    path: "net/fabricmc/fabric-api/fabric-api",
    title: "Fabric API",
    summary: "Hooks and helpers most Fabric mods build upon.",
    source: "https://github.com/FabricMC/fabric-api",
  },
  "fabric-language-kotlin": {
    path: "net/fabricmc/fabric-language-kotlin",
    title: "Fabric Language Kotlin",
    summary: "Lets Fabric load mods written in Kotlin.",
    source: "https://github.com/FabricMC/fabric-language-kotlin",
  },
};

const toProject = (id) => ({
  id,
  type: "mod",
  title: ARTIFACTS[id].title,
  summary: ARTIFACTS[id].summary,
  author: "FabricMC",
  loaders: ["fabric"],
  links: { source: ARTIFACTS[id].source },
});

async function load(path) {
  const answer = await xc.http.fetch(`${REPOSITORY}/${path}`);
  if (!answer.ok) throw new Error(`HTTP ${answer.status} for ${path}`);
  return answer.text();
}

/** `0.170.1+26.4.1` is made for Minecraft 26.4.1. Other suffixes say nothing about it. */
function minecraftVersion(version) {
  const suffix = version.split("+")[1] ?? "";
  return /^\d+\.\d+(\.\d+)?$/.test(suffix) ? suffix : null;
}

export function search({ text, offset, limit }) {
  const wanted = text.trim().toLowerCase();
  const found = Object.keys(ARTIFACTS)
    .map(toProject)
    .filter((project) => `${project.title} ${project.summary}`.toLowerCase().includes(wanted));
  return { items: found.slice(offset, offset + limit), total: found.length };
}

export function project(id) {
  if (!ARTIFACTS[id]) throw new Error(`unknown project ${id}`);
  return { ...toProject(id), body: ARTIFACTS[id].summary };
}

export async function versions(id, { mcVersion }) {
  const { path } = ARTIFACTS[id];
  const name = path.split("/").at(-1);
  const listing = await load(`${path}/maven-metadata.xml`);
  const newest = [...listing.matchAll(/<version>([^<]+)<\/version>/g)]
    .map((match) => match[1])
    .filter((version) => {
      const made = minecraftVersion(version);
      return !mcVersion || !made || made === mcVersion;
    })
    .reverse()
    .slice(0, Number(xc.settings.get("count")));
  const found = await Promise.all(
    newest.map(async (version) => {
      const file = `${name}-${version}.jar`;
      const made = minecraftVersion(version);
      return {
        id: version,
        name: version,
        mcVersions: made ? [made] : [],
        loaders: ["fabric"],
        files: [
          {
            name: file,
            url: `${REPOSITORY}/${path}/${version}/${file}`,
            hashes: { sha512: (await load(`${path}/${version}/${file}.sha512`)).trim() },
          },
        ],
      };
    }),
  );
  return { versions: found };
}
