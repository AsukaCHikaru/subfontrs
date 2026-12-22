#!/usr/bin/env node
import { spawnSync } from "node:child_process";
import { existsSync } from "node:fs";
import { fileURLToPath } from "node:url";

const platform = `${process.platform}-${process.arch}`;
const binary = fileURLToPath(
  new URL(`./bin/${platform}/subfontrs`, import.meta.url),
);

if (!existsSync(binary)) {
  console.error(`subfontrs: ${platform} is not supported`);
  process.exit(1);
}

const { status, error } = spawnSync(binary, process.argv.slice(2), {
  stdio: "inherit",
});
if (error) {
  console.error(`subfontrs: ${error.message}`);
}
process.exit(status ?? 1);
