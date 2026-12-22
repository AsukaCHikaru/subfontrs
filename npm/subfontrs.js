#!/usr/bin/env node
import { spawnSync } from "node:child_process";
import { createRequire } from "node:module";

const name = `@asukawang/subfontrs-${process.platform}-${process.arch}`;

const findBinary = () => {
  try {
    return createRequire(import.meta.url).resolve(`${name}/subfontrs`);
  } catch {
    console.error(
      `subfontrs: ${name} is not installed. Either this platform is not supported, or optional dependencies were skipped.`,
    );
    process.exit(1);
  }
};

const { status, error } = spawnSync(findBinary(), process.argv.slice(2), {
  stdio: "inherit",
});
if (error) {
  console.error(`subfontrs: ${error.message}`);
}
process.exit(status ?? 1);
