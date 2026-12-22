// Assembles the npm packages in dist/ from artifacts/<platform>/subfontrs.
// The version comes from Cargo.toml.

import {
  chmodSync,
  cpSync,
  mkdirSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { join, resolve } from "node:path";

const root = resolve(import.meta.dirname, "..");
const dist = join(root, "dist");
const platforms = [
  { os: "darwin", cpu: "arm64" },
  { os: "linux", cpu: "x64", libc: "glibc" },
];

const [, version] = readFileSync(join(root, "Cargo.toml"), "utf8").match(
  /^version = "(.+)"$/m,
);
const shared = {
  version,
  license: "MIT",
  author: { name: "Asuka Wang" },
  repository: {
    type: "git",
    url: "git+https://github.com/AsukaCHikaru/subfontrs.git",
  },
  publishConfig: { access: "public" },
};

const writePackage = (directory, manifest) => {
  const target = join(dist, directory);
  mkdirSync(target, { recursive: true });
  writeFileSync(
    join(target, "package.json"),
    `${JSON.stringify({ ...manifest, ...shared }, null, 2)}\n`,
  );
  for (const file of ["LICENSE", "THIRD_PARTY_LICENSES"]) {
    cpSync(join(root, file), join(target, file));
  }
  return target;
};

rmSync(dist, { recursive: true, force: true });

for (const { os, cpu, libc } of platforms) {
  const target = writePackage(`${os}-${cpu}`, {
    name: `@asukawang/subfontrs-${os}-${cpu}`,
    description: `The ${os}-${cpu} binary of @asukawang/subfontrs`,
    os: [os],
    cpu: [cpu],
    ...(libc && { libc: [libc] }),
    files: ["subfontrs", "THIRD_PARTY_LICENSES"],
  });
  cpSync(
    join(root, "artifacts", `${os}-${cpu}`, "subfontrs"),
    join(target, "subfontrs"),
  );
  // Artifacts lose their permissions on GitHub Actions
  chmodSync(join(target, "subfontrs"), 0o755);
}

const main = writePackage("subfontrs", {
  name: "@asukawang/subfontrs",
  description:
    "Subsets the web fonts of static pages to the characters they use",
  keywords: ["font", "subset", "woff2", "subfont"],
  type: "module",
  bin: { subfontrs: "subfontrs.js" },
  files: ["subfontrs.js", "THIRD_PARTY_LICENSES"],
  engines: { node: ">=18" },
  optionalDependencies: Object.fromEntries(
    platforms.map(({ os, cpu }) => [
      `@asukawang/subfontrs-${os}-${cpu}`,
      version,
    ]),
  ),
});
cpSync(join(root, "README.md"), join(main, "README.md"));
cpSync(join(root, "npm", "subfontrs.js"), join(main, "subfontrs.js"));
chmodSync(join(main, "subfontrs.js"), 0o755);
console.log(`Packed ${version}`);
