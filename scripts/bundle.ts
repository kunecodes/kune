#!/usr/bin/env bun
// Builds the macOS app bundle: target/release/Kune.app, or target/debug/Kune Dev.app with --dev.
// Usage: bun scripts/bundle.ts [--dev]

import { copyFileSync, existsSync, mkdirSync, readFileSync, utimesSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const root = join(import.meta.dir, "..");

// `images`: where crates/kune/build.rs put the app icons.
export type Build = { ok: boolean; icns?: string; images?: string };

export async function cargoBuild(release: boolean): Promise<Build> {
  const args = ["cargo", "build", "-p", "kune", "--message-format=json-render-diagnostics"];
  if (release) args.push("--release");
  // Without `env`, Bun leaves out what was set since the script started.
  const proc = Bun.spawn(args, { cwd: root, env: process.env, stdout: "pipe", stderr: "inherit" });
  const output = await new Response(proc.stdout).text();
  const ok = (await proc.exited) === 0;

  const outDirs = new Map<string, string>();
  let kune: string | undefined;
  for (const line of output.split("\n")) {
    if (!line.startsWith("{")) continue;
    const msg = JSON.parse(line);
    if (msg.reason === "build-script-executed") outDirs.set(msg.package_id, msg.out_dir);
    if (msg.reason === "compiler-artifact" && msg.target?.name === "kune" && msg.executable) {
      kune = msg.package_id;
    }
  }
  const outDir = kune && outDirs.get(kune);
  return { ok, icns: outDir ? join(outDir, "kune.icns") : undefined, images: outDir };
}

// Returns the executable inside the bundle.
export function writeBundle(dev: boolean, executable: string, icns: string): string {
  const name = dev ? "Kune Dev" : "Kune";
  const id = dev ? "codes.kune.Kune-Dev" : "codes.kune.Kune";
  const manifest = Bun.TOML.parse(
    readFileSync(join(root, "crates", "kune", "Cargo.toml"), "utf8"),
  ) as { package: { version: string } };
  const version = manifest.package.version;

  const contents = join(root, "target", dev ? "debug" : "release", `${name}.app`, "Contents");
  mkdirSync(join(contents, "MacOS"), { recursive: true });
  mkdirSync(join(contents, "Resources"), { recursive: true });
  const binary = join(contents, "MacOS", "kune");
  copyFileSync(executable, binary);
  const icon = join(contents, "Resources", "AppIcon.icns");
  const iconChanged = !existsSync(icon) || !readFileSync(icon).equals(readFileSync(icns));
  if (iconChanged) copyFileSync(icns, icon);
  writeFileSync(
    join(contents, "Info.plist"),
    `<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key><string>en</string>
  <key>CFBundleDisplayName</key><string>${name}</string>
  <key>CFBundleExecutable</key><string>kune</string>
  <key>CFBundleIconFile</key><string>AppIcon</string>
  <key>CFBundleIdentifier</key><string>${id}</string>
  <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
  <key>CFBundleName</key><string>${name}</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>${version}</string>
  <key>CFBundleVersion</key><string>${version}</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.developer-tools</string>
  <key>LSMinimumSystemVersion</key><string>10.15.7</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSMicrophoneUsageDescription</key><string>To write what you say when you dictate. It stays on this Mac.</string>
</dict>
</plist>
`,
  );
  // The Dock caches icons per bundle until the bundle's date changes; an icon replaced
  // inside it keeps showing the old one, so touch the bundle and re-register it.
  if (iconChanged) {
    const app = join(contents, "..");
    const now = new Date();
    utimesSync(app, now, now);
    Bun.spawnSync([LSREGISTER, "-f", app]);
  }
  return binary;
}

const LSREGISTER =
  "/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister";

if (import.meta.main) {
  if (process.platform !== "darwin") {
    console.error("bundle.ts builds a macOS app bundle; run it on macOS");
    process.exit(1);
  }
  const dev = process.argv.includes("--dev");
  const build = await cargoBuild(!dev);
  if (!build.ok || !build.icns) process.exit(1);
  const binary = writeBundle(dev, join(root, "target", dev ? "debug" : "release", "kune"), build.icns);
  const app = join(binary, "..", "..", "..");
  // Ad-hoc signature, so the bundle runs locally; distribution needs a Developer ID and notarization.
  const sign = Bun.spawnSync(["codesign", "--force", "--sign", "-", app], { stdio: ["inherit", "inherit", "inherit"] });
  if (sign.exitCode !== 0) process.exit(1);
  console.log(`\n✓ ${app}\n`);
}
