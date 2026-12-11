#!/usr/bin/env bun
// Fetches Solar icons from the Iconify API into assets/icons/.
// Usage: bun scripts/icon.ts [--flip] <icon>[=<file-name>] ...
//   bun scripts/icon.ts home-2-linear settings-bold
//   bun scripts/icon.ts solar:home-2-linear=home
//   bun scripts/icon.ts --flip sidebar-minimalistic-linear=sidebar-left
// --flip mirrors every icon in the call horizontally.
// Browse names at https://icon-sets.iconify.design/solar/

import { mkdir } from "node:fs/promises";
import { join } from "node:path";

const outDir = join(import.meta.dir, "..", "assets", "icons");
const flip = process.argv.includes("--flip");
const args = process.argv.slice(2).filter((arg) => arg !== "--flip");

if (args.length === 0) {
  console.error("usage: bun scripts/icon.ts [--flip] <icon>[=<file-name>] ...");
  process.exit(1);
}

await mkdir(outDir, { recursive: true });

let failed = false;
for (const arg of args) {
  const [rawIcon, rawName] = arg.split("=");
  const icon = rawIcon.replace(/^solar:/, "");
  const name = (rawName ?? icon).replace(/\.svg$/, "");

  // height=auto makes Iconify emit pixel dimensions instead of "1em", which usvg can't size.
  const query = flip ? "height=auto&flip=horizontal" : "height=auto";
  const res = await fetch(`https://api.iconify.design/solar/${icon}.svg?${query}`);
  if (!res.ok) {
    console.error(`✗ ${icon}: ${res.status} (not found?)`);
    failed = true;
    continue;
  }

  const path = join(outDir, `${name}.svg`);
  await Bun.write(path, await res.text());
  console.log(`✓ ${icon} → assets/icons/${name}.svg`);
}

process.exit(failed ? 1 : 0);
