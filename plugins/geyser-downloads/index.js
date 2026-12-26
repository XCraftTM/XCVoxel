// A store for a server with its own API. Shows how to translate foreign answers into the shape
// XCVoxel expects. Types: sdk/xcvoxel-plugin.d.ts

const API = "https://download.geysermc.org/v2/projects";
const LOADERS = ["fabric", "neoforge"];

const PROJECTS = {
  geyser: {
    title: "Geyser",
    summary: "Lets Bedrock Edition players join Java Edition worlds and servers.",
    source: "https://github.com/GeyserMC/Geyser",
  },
  floodgate: {
    title: "Floodgate",
    summary: "Lets Bedrock Edition players join without a Java Edition account.",
    source: "https://github.com/GeyserMC/Floodgate",
  },
  hydraulic: {
    title: "Hydraulic",
    summary: "Companion to Geyser that makes modded blocks and items work on Bedrock Edition.",
    source: "https://github.com/GeyserMC/Hydraulic",
  },
};

const toProject = (id) => ({
  id,
  type: "mod",
  title: PROJECTS[id].title,
  summary: PROJECTS[id].summary,
  author: "GeyserMC",
  loaders: LOADERS,
  links: { page: "https://geysermc.org/download", source: PROJECTS[id].source },
});

/** The newest builds of a project. The server lists versions from old to new. */
async function newestBuilds(id) {
  const { versions } = await xc.http.getJson(`${API}/${id}`);
  const newest = versions.at(-1);
  const { builds } = await xc.http.getJson(`${API}/${id}/versions/${newest}/builds`);
  return builds.slice(-15).reverse().map((build) => ({ ...build, version: newest }));
}

export function search({ text, offset, limit }) {
  const wanted = text.trim().toLowerCase();
  const found = Object.keys(PROJECTS)
    .map(toProject)
    .filter((project) => `${project.title} ${project.summary}`.toLowerCase().includes(wanted));
  return { items: found.slice(offset, offset + limit), total: found.length };
}

export function project(id) {
  if (!PROJECTS[id]) throw new Error(`unknown project ${id}`);
  return { ...toProject(id), body: PROJECTS[id].summary };
}

export async function versions(id, { loaders }) {
  const wanted = LOADERS.filter((loader) => loaders.length === 0 || loaders.includes(loader));
  const found = [];
  for (const build of await newestBuilds(id)) {
    for (const loader of wanted) {
      const file = build.downloads[loader];
      if (!file) continue;
      found.push({
        id: `${build.version}-${build.build}-${loader}`,
        name: `${build.version} build ${build.build}`,
        channel: build.channel === "default" ? "release" : "beta",
        // The server does not say which Minecraft versions fit, so none are listed.
        mcVersions: [],
        loaders: [loader],
        published: build.time,
        changelog: build.changes.map((change) => `- ${change.summary}`).join("\n"),
        files: [
          {
            name: file.name,
            url: `${API}/${id}/versions/${build.version}/builds/${build.build}/downloads/${loader}`,
            hashes: { sha256: file.sha256 },
          },
        ],
      });
    }
  }
  return { versions: found };
}
