#!/usr/bin/env bun
// Makes a release's files in dist/<version>/. Doesn't publish anything.
// Usage:
//   bun scripts/release.ts pack        builds Kune and packs it for this system
//   bun scripts/release.ts sign        signs what's in dist/<version>/, once every system's is there
//   bun scripts/release.ts key <file>  makes a new signing key and prints its public half
// The signing key is a PEM: $KUNE_UPDATE_KEY, or the file ~/.kune-release/update-key.pem.
// docs/crates/updater.md says how the files are used.

import { createHash, createPrivateKey, createPublicKey, generateKeyPairSync, sign } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, join } from "node:path";
import { cargoBuild, writeBundle } from "./bundle";
import { makeDmg } from "./dmg";

const root = join(import.meta.dir, "..");
const manifest = Bun.TOML.parse(readFileSync(join(root, "crates/kune/Cargo.toml"), "utf8")) as {
  package: { version: string };
};
const version = manifest.package.version;
const dist = join(root, "dist", version);
// As in `updater::manifest::target`.
const os = { win32: "windows", darwin: "macos", linux: "linux" }[process.platform as string];
const target = `${os}-${{ x64: "x86_64", arm64: "aarch64" }[process.arch as string]}`;

function fail(message: string): never {
  console.error(`✗ ${message}`);
  process.exit(1);
}

function run(...args: string[]) {
  const env = { ...process.env, COPYFILE_DISABLE: "1" };
  if (Bun.spawnSync(args, { stdio: ["inherit", "inherit", "inherit"], env }).exitCode !== 0) {
    fail(args.join(" "));
  }
}

function publicHalf(pem: string): string {
  const der = createPublicKey(createPrivateKey(pem)).export({ type: "spki", format: "der" });
  return der.subarray(-32).toString("base64");
}

// sherpa-onnx's prebuilt macOS libraries name the GitHub runner they were built on, whose home is
// the same as that of the one packing Kune.
const PREBUILT = /\/Users\/runner\/work\/(sherpa-onnx|onnxruntime-build)\//g;

function namesHome(binary: Buffer): boolean {
  const home = Buffer.from(homedir()).toString("latin1");
  return binary.toString("latin1").replace(PREBUILT, "").includes(home);
}

async function pack() {
  // Panic messages name source files; keep this machine's folders and user out of them.
  const flags = [homedir(), root].map((folder, i) => `--remap-path-prefix=${folder}=${i ? "kune" : "~"}`);
  // A clean Windows doesn't have the C++ runtime.
  if (process.platform === "win32") flags.push("-Ctarget-feature=+crt-static");
  process.env.CARGO_ENCODED_RUSTFLAGS = flags.join("\x1f");
  const build = await cargoBuild(true);
  if (!build.ok) process.exit(1);
  const release = join(root, "target", "release");
  const binary = readFileSync(join(release, process.platform === "win32" ? "kune.exe" : "kune"));
  if (namesHome(binary)) fail(`the build names ${homedir()}`);
  let payload = process.platform === "win32" ? "kune.exe" : "kune";
  if (process.platform === "darwin") {
    if (!build.icns) fail("no icon");
    writeBundle(false, join(release, "kune"), build.icns!);
    payload = "Kune.app";
    codesign(join(release, payload));
    notarize(join(release, payload));
  }
  mkdirSync(dist, { recursive: true });
  const name = `kune-${version}-${target}.tar.gz`;
  // Windows' own tar takes `C:` for a host name in some builds, so give it relative paths.
  const archive = Bun.spawnSync(["tar", "-czf", `../../dist/${version}/${name}`, payload], {
    cwd: release,
    env: { ...process.env, COPYFILE_DISABLE: "1" },
    stdio: ["inherit", "inherit", "inherit"],
  });
  if (archive.exitCode !== 0) fail("tar");
  console.log(`✓ dist/${version}/${name}`);
  if (process.platform === "win32") installer(join(release, payload), build.images ?? fail("no icon"));
  if (process.platform === "darwin") diskImage(join(release, payload));
}

// A Developer ID Application certificate's name. Without one the app is signed ad hoc: it runs, but
// other Macs block it until the user allows it in System Settings.
const identity = process.env.KUNE_CODESIGN_IDENTITY;
// Made with `xcrun notarytool store-credentials <profile>`.
const notary = process.env.KUNE_NOTARY_PROFILE;

function codesign(path: string) {
  const developer = identity ? ["--timestamp", "--options", "runtime"] : [];
  // The hardened runtime gives silence for the microphone without this, and never asks.
  if (identity && path.endsWith(".app")) developer.push("--entitlements", join(root, "scripts/entitlements.plist"));
  run("codesign", "--force", ...developer, "--sign", identity ?? "-", path);
  run("codesign", "--verify", "--strict", path);
}

// Has Apple check it, and attaches the answer, so it opens offline too.
function notarize(path: string) {
  if (!notary) return;
  if (!identity) fail("notarizing needs KUNE_CODESIGN_IDENTITY too");
  let upload = path;
  if (path.endsWith(".app")) {
    upload = `${path}.zip`;
    run("ditto", "-c", "-k", "--keepParent", path, upload);
  }
  run("xcrun", "notarytool", "submit", upload, "--keychain-profile", notary!, "--wait");
  if (upload !== path) rmSync(upload);
  // Fails if Apple turned it down, which `submit` doesn't.
  run("xcrun", "stapler", "staple", path);
}

// Only for the first install, like the Windows installer.
function diskImage(app: string) {
  const name = `kune-${version}-${target}.dmg`;
  const path = join(dist, name);
  makeDmg(app, path);
  if (identity) codesign(path);
  notarize(path);
  console.log(`✓ dist/${version}/${name}`);
  if (!identity) console.warn("! signed ad hoc: other Macs block it until it's allowed in System Settings");
  else if (!notary) console.warn("! not notarized: other Macs block it until it's allowed in System Settings");
}

// Only for the first install; updates use the archive.
function installer(executable: string, images: string) {
  const compiler = [process.env.LOCALAPPDATA && join(process.env.LOCALAPPDATA, "Programs"), process.env.ProgramFiles]
    .map((place) => place && join(place, "Inno Setup 7", "ISCC.exe"))
    .find((path) => path && existsSync(path));
  if (!compiler) fail("Inno Setup 7 is missing: winget install JRSoftware.InnoSetup.7");
  const name = `kune-${version}-${target}-setup`;
  const defines = {
    Version: version,
    FileVersion: version.split(/[-+]/)[0],
    Architecture: process.arch === "arm64" ? "arm64" : "x64compatible",
    Executable: executable,
    Images: images,
    Output: dist,
    Name: name,
  };
  const args = Object.entries(defines).map(([key, value]) => `/D${key}=${value}`);
  run(compiler!, "/Qp", ...args, join(root, "scripts", "installer.iss"));
  console.log(`✓ dist/${version}/${name}.exe`);
}

// The one the packed builds trust, as in crates/updater/src/source.rs.
function trustedKey(): string {
  const source = readFileSync(join(root, "crates/updater/src/source.rs"), "utf8");
  const built = source.match(/"KUNE_UPDATE_PUBLIC_KEY"[^}]*None => "([^"]+)"/)?.[1];
  return process.env.KUNE_UPDATE_PUBLIC_KEY ?? built ?? fail("no public key in source.rs");
}

function signAll() {
  const file = join(homedir(), ".kune-release", "update-key.pem");
  const pem = process.env.KUNE_UPDATE_KEY ?? (existsSync(file) ? readFileSync(file, "utf8") : fail(`no key: ${file}`));
  if (publicHalf(pem) !== trustedKey()) fail(`this key is for ${publicHalf(pem)}, but Kune trusts ${trustedKey()}`);
  const files: Record<string, { name: string; size: number; sha256: string }> = {};
  for (const name of existsSync(dist) ? readdirSync(dist) : []) {
    const found = name.match(/^kune-.+-((?:windows|macos|linux)-(?:x86_64|aarch64))\.tar\.gz$/);
    if (!found) continue;
    const bytes = readFileSync(join(dist, name));
    files[found[1]!] = { name, size: bytes.length, sha256: createHash("sha256").update(bytes).digest("hex") };
  }
  if (Object.keys(files).length === 0) fail(`nothing packed in dist/${version}`);
  const json = Buffer.from(JSON.stringify({ version, files }, null, 2));
  writeFileSync(join(dist, "update.json"), json);
  writeFileSync(join(dist, "update.json.sig"), sign(null, json, createPrivateKey(pem)).toString("base64"));
  console.log(`✓ signed ${Object.keys(files).join(", ")} for the public key ${publicHalf(pem)}`);
}

function key(file: string | undefined) {
  if (!file) fail("say where to save it");
  if (existsSync(file!)) fail(`${file} is there already`);
  const { privateKey } = generateKeyPairSync("ed25519");
  const pem = privateKey.export({ type: "pkcs8", format: "pem" }) as string;
  mkdirSync(dirname(file!), { recursive: true });
  writeFileSync(file!, pem, { mode: 0o600 });
  console.log(publicHalf(pem));
}

const [command, argument] = process.argv.slice(2);
if (command === "pack") await pack();
else if (command === "sign") signAll();
else if (command === "key") key(argument);
else fail("usage: bun scripts/release.ts pack | sign | key <file>");
