import { isWindows } from "@/lib/platform";

function trimSeparators(path: string): string {
    const trimmed = path.replace(/[\\/]+$/, "");
    return trimmed === "" ? path : trimmed;
}

export function folderName(path: string): string {
    const trimmed = trimSeparators(path);
    return trimmed.split(/[\\/]/).pop() || trimmed;
}

function normalize(path: string): string {
    return isWindows ? path.replaceAll("/", "\\").toLowerCase() : path;
}

export function samePath(a: string, b: string): boolean {
    return normalize(trimSeparators(a)) === normalize(trimSeparators(b));
}

export function tildePath(path: string, home: string | null): string {
    if (!home) return path;
    const root = trimSeparators(home);
    const rest = path.slice(root.length);
    if (normalize(path.slice(0, root.length)) !== normalize(root)) return path;
    if (rest !== "" && !/^[\\/]/.test(rest)) return path;
    return `~${rest}`;
}
