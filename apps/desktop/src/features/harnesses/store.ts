import type { HarnessInfo } from "@kunecodes/shared";
import { create } from "zustand";
import { listHarnesses, updateHarness as runUpdate } from "@/features/harnesses/api";
import { harnessLabel } from "@/features/harnesses/components/HarnessIcon";
import { loadModels } from "@/features/harnesses/models";
import { toast } from "@/ui";

interface HarnessesState {
    // `null` until the first check answers.
    infos: HarnessInfo[] | null;
    checkedAt: number | null;
    checking: boolean;
    updating: Record<string, boolean>;
}

export const useHarnesses = create<HarnessesState>()(() => ({
    infos: null,
    checkedAt: null,
    checking: false,
    updating: {}
}));

// Finds each CLI, its version and the newest release. Skipped while the last check is younger than `maxAge`.
export async function checkHarnesses(maxAge = 0): Promise<HarnessInfo[] | null> {
    const { checking, checkedAt, infos } = useHarnesses.getState();
    if (checking || (checkedAt !== null && Date.now() - checkedAt < maxAge)) return infos;
    useHarnesses.setState({ checking: true });
    try {
        const next = await listHarnesses();
        useHarnesses.setState({ infos: next, checkedAt: Date.now() });
        return next;
    } catch (err) {
        console.error("harnesses: check failed", err);
        return useHarnesses.getState().infos;
    } finally {
        useHarnesses.setState({ checking: false });
    }
}

const setUpdating = (harness: string, updating: boolean) =>
    useHarnesses.setState((s) => ({ updating: { ...s.updating, [harness]: updating } }));

export async function updateHarness(harness: string): Promise<void> {
    if (useHarnesses.getState().updating[harness]) return;
    const label = harnessLabel(harness);
    const before = useHarnesses.getState().infos?.find((info) => info.id === harness)?.version;
    const id = toast.loading(`Updating ${label}…`);
    const settle = (type: "success" | "error", title: string, description?: string) =>
        toast.update(id, { type, title, description, timeout: 6000 });
    setUpdating(harness, true);
    try {
        const output = await runUpdate(harness);
        const after = (await checkHarnesses())?.find((info) => info.id === harness)?.version;
        if (after && after !== before) {
            void loadModels(harness, true, true);
            settle("success", `${label} updated to ${after}`);
        } else {
            settle("success", `${label} is up to date`, lastLine(output));
        }
    } catch (err) {
        settle("error", `Couldn't update ${label}`, String(err));
    } finally {
        setUpdating(harness, false);
    }
}

function lastLine(text: string): string | undefined {
    return text.trim().split(/\r?\n/).at(-1) || undefined;
}
