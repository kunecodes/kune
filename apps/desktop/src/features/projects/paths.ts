import { isWindows } from "@/lib/platform";

function trimSeparators(path: string): string {
    const trimmed = path.replace(/[\\/]+$/, "");
    return trimmed === "" ? path : trimmed;
}

export function folderName(path: string): string {
    const trimmed = trimSeparators(path);
    return trimmed.split(/[\\/]/).pop() || trimmed;
}

export function samePath(a: string, b: string): boolean {
    const norm = (path: string) => {
        const trimmed = trimSeparators(path);
        return isWindows ? trimmed.replaceAll("/", "\\").toLowerCase() : trimmed;
    };
    return norm(a) === norm(b);
}
