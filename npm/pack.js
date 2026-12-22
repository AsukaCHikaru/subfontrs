// Assembles the npm package in dist/, with the binaries from
// artifacts/<platform>/subfontrs. The version comes from Cargo.toml.

import {
  chmodSync,
  cpSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { join, resolve } from "node:path";

const root = resolve(import.meta.dirname, "..");
const dist = join(root, "dist");
const artifacts = join(root, "artifacts");

const [, version] = readFileSync(join(root, "Cargo.toml"), "utf8").match(
  /^version = "(.+)"$/m,
);
const manifest = {
  name: "@asukawang/subfontrs",
  version,
  description:
    "Subsets the web fonts of static pages to the characters they use",
  keywords: ["font", "subset", "woff2", "subfont"],
  license: "MIT",
  author: { name: "Asuka Wang" },
  repository: {
    type: "git",
    url: "git+https://github.com/AsukaCHikaru/subfontrs.git",
  },
  type: "module",
  bin: { subfontrs: "subfontrs.js" },
  files: ["bin", "subfontrs.js", "THIRD_PARTY_LICENSES"],
  engines: { node: ">=18" },
  publishConfig: { access: "public" },
};

rmSync(dist, { recursive: true, force: true });
mkdirSync(dist);
writeFileSync(
  join(dist, "package.json"),
  `${JSON.stringify(manifest, null, 2)}\n`,
);
for (const file of ["LICENSE", "THIRD_PARTY_LICENSES", "README.md"]) {
  cpSync(join(root, file), join(dist, file));
}
cpSync(join(root, "npm", "subfontrs.js"), join(dist, "subfontrs.js"));

const platforms = readdirSync(artifacts);
for (const platform of platforms) {
  const binary = join(dist, "bin", platform, "subfontrs");
  cpSync(join(artifacts, platform, "subfontrs"), binary);
  // Artifacts lose their permissions on GitHub Actions
  chmodSync(binary, 0o755);
}
console.log(`Packed ${version} for ${platforms.join(", ")}`);
