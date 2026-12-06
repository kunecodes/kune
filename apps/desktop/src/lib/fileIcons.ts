import {
    file as defaultFile,
    fileExtensions,
    fileNames,
    iconDefinitions
} from "material-icon-theme/dist/material-icons.json";

// Each SVG ships as its own asset; only its URL is bundled.
const urls = import.meta.glob<string>(
    "/node_modules/material-icon-theme/icons/*.svg",
    { eager: true, query: "?url", import: "default", exhaustive: true }
);

const definitions: Record<string, { iconPath: string }> = iconDefinitions;

function urlOf(icon: string): string {
    const path = definitions[icon]?.iconPath ?? "";
    const file = path.slice(path.lastIndexOf("/") + 1);
    return urls[`/node_modules/material-icon-theme/icons/${file}`] ?? "";
}

const lookup = (table: Record<string, string>, key: string) =>
    Object.hasOwn(table, key) ? table[key] : undefined;

// Resolved as VS Code does: the exact file name, then the longest extension (`test.ts` before `ts`).
export function fileIconUrl(path: string): string {
    const base = path.slice(path.search(/[^/\\]*$/)).toLowerCase();
    const exact = lookup(fileNames, base);
    if (exact) return urlOf(exact);
    for (let dot = base.indexOf("."); dot !== -1; dot = base.indexOf(".", dot + 1)) {
        const icon = lookup(fileExtensions, base.slice(dot + 1));
        if (icon) return urlOf(icon);
    }
    return urlOf(defaultFile);
}
