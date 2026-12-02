/**
 * Regenerates src-tauri/icons/{prod,dev} from the two source SVGs, and copies
 * the prod source to public/favicon.svg for the web view.
 *
 *   bun run icons
 *
 * Sources:
 *   src-tauri/icons/icon.svg      -> icons/prod  (dark, shipped builds)
 *   src-tauri/icons/icon.dev.svg  -> icons/dev   (light, `bun run dev:app`)
 *
 * Every platform but macOS wants the artwork full-bleed: Windows and Linux draw
 * their own frame around it, so padding the source just shrinks the icon inside
 * a box the OS already sized. macOS is the opposite — it draws nothing, and the
 * squircle in the source *is* the icon, so a full-bleed 1024 renders wider than
 * every stock app beside it in the dock.
 *
 * Apple's icon grid puts the rounded square at 824x824 inside a 1024x1024
 * canvas; the remaining 100px on each side is transparent margin, which is what
 * makes a dock line up. So the .icns is generated from a second, padded copy of
 * the same art, and only the .icns — the .ico and the PNGs stay full-bleed.
 *
 * Run this instead of `tauri icon` directly. `tauri icon` writes the whole set
 * from one source, which silently returns macOS to a full-bleed icon.
 */
import { cp, mkdtemp, readFile, rm, writeFile, copyFile, mkdir } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";

const root = join(import.meta.dir, "..");
const icons = join(root, "src-tauri", "icons");

const VARIANTS = [
    { out: "prod", source: "icon.svg" },
    { out: "dev", source: "icon.dev.svg" },
] as const;

/** `tauri icon` output no desktop target reads. */
const UNUSED = ["android", "ios"];

/** Apple's app icon grid, in the units the generated 1024px icon is measured in. */
const CANVAS = 1024;
const BODY = 824;

/** Wrap a source SVG's art in the padded canvas macOS expects. */
function macosSvg(svg: string, name: string): string {
    const viewBox = svg.match(/viewBox="\s*0\s+0\s+(\d+(?:\.\d+)?)\s+(\d+(?:\.\d+)?)\s*"/);
    if (!viewBox) throw new Error(`${name}: expected a viewBox starting at 0 0`);

    const [width, height] = [Number(viewBox[1]), Number(viewBox[2])];
    if (width !== height) throw new Error(`${name}: viewBox must be square, got ${width}x${height}`);

    const art = svg
        .replace(/^[\s\S]*?<svg[^>]*>/, "")
        .replace(/<\/svg>\s*$/, "")
        .trim();

    const inset = (CANVAS - BODY) / 2;
    const scale = BODY / width;

    return [
        `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ${CANVAS} ${CANVAS}" shape-rendering="geometricPrecision">`,
        `  <g transform="translate(${inset},${inset}) scale(${scale})">`,
        ...art.split("\n").map((line) => `    ${line}`),
        `  </g>`,
        `</svg>`,
        ``,
    ].join("\n");
}

/** Runs the project's own Tauri CLI (not `bunx`, which may fetch a different version). */
async function tauriIcon(input: string, output: string): Promise<void> {
    const proc = Bun.spawn([process.execPath, "run", "tauri", "icon", input, "--output", output], {
        cwd: root,
        stdout: "pipe",
        stderr: "pipe",
    });

    const [code, stdout, stderr] = await Promise.all([
        proc.exited,
        new Response(proc.stdout).text(),
        new Response(proc.stderr).text(),
    ]);

    if (code !== 0) throw new Error(`tauri icon failed for ${input}:\n${stdout}${stderr}`);
}

/**
 * Builds a variant in a scratch dir and only replaces icons/<out> once the
 * whole set exists, so a failed run never leaves a half-written directory and
 * files `tauri icon` stops producing don't linger.
 */
async function buildVariant({ out, source }: (typeof VARIANTS)[number]): Promise<void> {
    const sourcePath = join(icons, source);
    const svg = await readFile(sourcePath, "utf8");
    const padded = macosSvg(svg, source);

    const scratch = await mkdtemp(join(tmpdir(), `kune-icon-${out}-`));
    try {
        const full = join(scratch, "full");
        const mac = join(scratch, "mac");
        const paddedSvg = join(scratch, "icon.mac.svg");
        await writeFile(paddedSvg, padded);

        await Promise.all([tauriIcon(sourcePath, full), tauriIcon(paddedSvg, mac)]);

        await copyFile(join(mac, "icon.icns"), join(full, "icon.icns"));
        await Promise.all(UNUSED.map((dir) => rm(join(full, dir), { recursive: true, force: true })));

        const output = join(icons, out);
        await rm(output, { recursive: true, force: true });
        await cp(full, output, { recursive: true });
    } finally {
        await rm(scratch, { recursive: true, force: true });
    }

    console.log(`${source} -> icons/${out} (icon.icns padded for macOS)`);
}

await Promise.all(VARIANTS.map(buildVariant));

await mkdir(join(root, "public"), { recursive: true });
await copyFile(join(icons, "icon.svg"), join(root, "public", "favicon.svg"));
console.log("icon.svg -> public/favicon.svg");
