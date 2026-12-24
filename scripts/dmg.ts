// The macOS installer: a disk image with the app and a link to /Applications to drag it onto.
// `bun scripts/release.ts pack` makes it.

import { chmodSync, mkdtempSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, join } from "node:path";

const WINDOW = { x: 200, y: 160, width: 560, height: 380 };
const ICON = 128;
const APP = { x: 150, y: 165 };
const LINK = { x: 410, y: 165 };
// The logo's background, assets/logo/logo.svg.
const BACKGROUND = [0xf1, 0xee, 0xe6];

function run(args: string[], stdin?: string): Buffer {
  const { exitCode, stdout, stderr } = Bun.spawnSync(args, { stdin: stdin ? Buffer.from(stdin) : undefined });
  if (exitCode !== 0) throw new Error(`${args.join(" ")}: ${stderr.toString().trim()}`);
  return stdout;
}

export function makeDmg(app: string, to: string) {
  const folder = mkdtempSync(join(tmpdir(), "kune-dmg-"));
  try {
    // It becomes the volume's root, and temporary folders are private.
    chmodSync(folder, 0o755);
    run(["ditto", app, join(folder, basename(app))]);
    symlinkSync("/Applications", join(folder, "Applications"));
    writeFileSync(join(folder, ".DS_Store"), layout(basename(app)));
    // ULMO, the smallest, opens from macOS 10.15 on.
    run(["hdiutil", "create", "-quiet", "-ov", "-volname", "Kune", "-fs", "HFS+", "-format", "ULMO", "-srcfolder", folder, to]);
    run(["hdiutil", "verify", "-quiet", to]);
  } finally {
    rmSync(folder, { recursive: true, force: true });
  }
}

type Entry = { file: string; id: string; type: string; data: Buffer };

// How Finder shows the window. Written here because the other way, scripting Finder on a mounted
// image, needs a screen and a permission.
function layout(app: string): Buffer {
  const { x, y, width, height } = WINDOW;
  const [red, green, blue] = BACKGROUND.map((part) => `<real>${part / 255}</real>`);
  const window = plist(`
    <key>ContainerShowSidebar</key><false/>
    <key>ShowPathbar</key><false/>
    <key>ShowSidebar</key><false/>
    <key>ShowStatusBar</key><false/>
    <key>ShowTabView</key><false/>
    <key>ShowToolbar</key><false/>
    <key>WindowBounds</key><string>{{${x}, ${y}}, {${width}, ${height}}}</string>`);
  // `backgroundType` 1 is a color; a picture would need an alias to a file on the volume.
  const icons = plist(`
    <key>arrangeBy</key><string>none</string>
    <key>backgroundColorBlue</key>${blue}
    <key>backgroundColorGreen</key>${green}
    <key>backgroundColorRed</key>${red}
    <key>backgroundType</key><integer>1</integer>
    <key>gridOffsetX</key><real>0</real>
    <key>gridOffsetY</key><real>0</real>
    <key>gridSpacing</key><real>100</real>
    <key>iconSize</key><real>${ICON}</real>
    <key>labelOnBottom</key><true/>
    <key>showIconPreview</key><true/>
    <key>showItemInfo</key><false/>
    <key>textSize</key><real>13</real>
    <key>viewOptionsVersion</key><integer>1</integer>`);
  // Finder looks these up by name, then ID, so they have to be in that order.
  return dsStore([
    { file: ".", id: "bwsp", type: "blob", data: blob(window) },
    { file: ".", id: "icvl", type: "type", data: Buffer.from("icnv") },
    { file: ".", id: "icvp", type: "blob", data: blob(icons) },
    { file: ".", id: "vSrn", type: "long", data: u32(1) },
    { file: "Applications", id: "Iloc", type: "blob", data: blob(place(LINK)) },
    { file: app, id: "Iloc", type: "blob", data: blob(place(APP)) },
  ]);
}

const u32 = (...values: number[]) => {
  const bytes = Buffer.alloc(values.length * 4);
  values.forEach((value, i) => bytes.writeUInt32BE(value, i * 4));
  return bytes;
};
const blob = (data: Buffer) => Buffer.concat([u32(data.length), data]);
const place = ({ x, y }: { x: number; y: number }) => u32(x, y, 0xffffffff, 0xffff0000);
const plist = (dict: string) =>
  run(
    ["plutil", "-convert", "binary1", "-o", "-", "-"],
    `<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict>${dict}</dict></plist>`,
  );

// A .DS_Store is a B-tree, here one leaf, in blocks a buddy allocator hands out: each block's size
// is a power of two, and its address holds the size's exponent in the low five bits. Addresses
// count from after the file's first four bytes.
// https://metacpan.org/dist/Mac-Finder-DSStore/view/DSStoreFormat.pod
function dsStore(entries: Entry[]): Buffer {
  const TREE = { at: 0x20, bits: 5 };
  const ROOT = { at: 0x800, bits: 11 };
  const LEAF = { at: 0x1000, bits: 12 };
  const records = entries.map(({ file, id, type, data }) =>
    Buffer.concat([u32(file.length), Buffer.from(file, "utf16le").swap16(), Buffer.from(id + type), data]),
  );
  const leaf = Buffer.concat([u32(0, entries.length), ...records]);
  if (leaf.length > 1 << LEAF.bits) throw new Error("the window's layout doesn't fit in one block");

  // Block numbers: 0 is the root, 1 the tree, 2 the leaf.
  const addresses = new Array<number>(256).fill(0);
  [ROOT, TREE, LEAF].forEach(({ at, bits }, i) => (addresses[i] = at | bits));
  const used = [TREE, ROOT, LEAF].map(({ at }) => at);
  const free = Array.from({ length: 32 }, (_, bits) => {
    const at = bits > 5 && bits < 31 ? 2 ** bits : 0;
    return at && !used.includes(at) ? u32(1, at) : u32(0);
  });
  const root = Buffer.concat([u32(3, 0, ...addresses, 1), Buffer.from("\x04DSDB"), u32(1), ...free]);

  const file = Buffer.alloc(4 + LEAF.at + (1 << LEAF.bits));
  const write = (at: number, data: Buffer) => data.copy(file, 4 + at);
  file.writeUInt32BE(1, 0);
  write(0, Buffer.concat([Buffer.from("Bud1"), u32(ROOT.at, 1 << ROOT.bits, ROOT.at)]));
  write(TREE.at, u32(2, 0, entries.length, 1, 0x1000));
  write(ROOT.at, root);
  write(LEAF.at, leaf);
  return file;
}
