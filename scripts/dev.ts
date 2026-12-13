#!/usr/bin/env bun
// Rebuilds and relaunches the app whenever crates/ or assets/ change.
// assets/themes/ is skipped: debug builds reload themes live.
// Usage: bun scripts/dev.ts

import { copyFileSync, existsSync, statSync, watch } from "node:fs";
import { join } from "node:path";
import type { Subprocess } from "bun";
import { cargoBuild, writeBundle } from "./bundle";

const root = join(import.meta.dir, "..");
const ext = process.platform === "win32" ? ".exe" : "";
const built = join(root, "target", "debug", `kune${ext}`);
// Running a copy keeps the built exe unlocked, so Windows can rebuild while the app is open.
// On macOS the copy goes into target/debug/Kune Dev.app, for the dock icon and name.
const running = join(root, "target", "debug", `kune-dev${ext}`);

let app: Subprocess | undefined;
let building = false;
let pending = false;
let debounce: Timer | undefined;

async function stop() {
  if (!app) return;
  app.kill();
  await app.exited;
  app = undefined;
}

async function cycle() {
  if (building) {
    pending = true;
    return;
  }
  building = true;
  while (true) {
    pending = false;
    const before = existsSync(built) ? statSync(built).mtimeMs : 0;
    const build = await cargoBuild(false);
    if (pending) continue;
    if (build.ok) {
      if (app && statSync(built).mtimeMs === before) break;
      await stop();
      let exe = running;
      if (process.platform === "darwin" && build.icns) exe = writeBundle(true, built, build.icns);
      else copyFileSync(built, running);
      app = Bun.spawn([exe], { cwd: root, stdio: ["inherit", "inherit", "inherit"] });
      console.log("\n▶ kune running\n");
    } else {
      console.log("\n✗ build failed, keeping the previous app\n");
    }
    break;
  }
  building = false;
}

function schedule() {
  clearTimeout(debounce);
  debounce = setTimeout(cycle, 150);
}

watch(join(root, "crates"), { recursive: true }, schedule);
watch(join(root, "assets"), { recursive: true }, (_, file) => {
  if (file && file.split(/[\\/]/)[0] === "themes") return;
  schedule();
});

for (const signal of ["SIGINT", "SIGTERM"] as const) {
  process.on(signal, async () => {
    await stop();
    process.exit(0);
  });
}

cycle();
