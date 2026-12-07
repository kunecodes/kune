import type { Model, ModelChoice } from "@kunecodes/shared";
import { useEffect } from "react";
import { create } from "zustand";
import { persist } from "zustand/middleware";
import { listModels } from "@/features/harnesses/api";

export const AGENT_DEFAULT: ModelChoice = { model: null, effort: null, fast: false };

interface ModelsState {
    // Kept across launches so the picker has a list before the agent answers.
    lists: Record<string, Model[]>;
    // What new threads start on, per harness: the last pick on this device.
    last: Record<string, ModelChoice>;
    // Starred model ids, listed first.
    starred: string[];
    status: Record<string, "loading" | "loaded" | "failed">;
}

const useModelsStore = create<ModelsState>()(
    persist((): ModelsState => ({ lists: {}, last: {}, starred: [], status: {} }), {
        name: "kune.models",
        version: 1,
        // Version 0 stored choices without fast mode and lists with `legacy`.
        migrate: () => ({ lists: {}, last: {}, starred: [], status: {} }),
        partialize: ({ lists, last, starred }) => ({ lists, last, starred })
    })
);

// `retry` asks again after a failure; `refresh` also makes the agent list its models anew.
export async function loadModels(harness: string, retry = false, refresh = false): Promise<void> {
    const status = useModelsStore.getState().status[harness];
    if (status === "loading" || (status && !retry && !refresh)) return;
    const mark = (next: "loading" | "loaded" | "failed") =>
        useModelsStore.setState((s) => ({ status: { ...s.status, [harness]: next } }));
    mark("loading");
    try {
        const models = await listModels(harness, refresh);
        useModelsStore.setState((s) => ({ lists: { ...s.lists, [harness]: models } }));
        mark("loaded");
    } catch (err) {
        console.error("models: list failed", err);
        mark("failed");
    }
}

const NO_MODELS: Model[] = [];

export function useModels(harness: string) {
    const models = useModelsStore((s) => s.lists[harness] ?? NO_MODELS);
    const status = useModelsStore((s) => s.status[harness]);
    useEffect(() => {
        void loadModels(harness);
    }, [harness]);
    return { models, status };
}

export function modelsOf(harness: string): Model[] {
    return useModelsStore.getState().lists[harness] ?? NO_MODELS;
}

export function useLastChoice(harness: string): ModelChoice {
    return useModelsStore((s) => s.last[harness] ?? AGENT_DEFAULT);
}

export function rememberChoice(harness: string, choice: ModelChoice): void {
    useModelsStore.setState((s) => ({ last: { ...s.last, [harness]: choice } }));
}

export function useStarred(): [string[], (id: string) => void] {
    const starred = useModelsStore((s) => s.starred);
    const toggle = (id: string) =>
        useModelsStore.setState((s) => ({
            starred: s.starred.includes(id) ? s.starred.filter((other) => other !== id) : [...s.starred, id]
        }));
    return [starred, toggle];
}

// The model a choice runs on: its own pick, else the agent's default, else the first.
export function resolveModel(models: Model[], choice: ModelChoice): Model | undefined {
    const picked = choice.model === null ? undefined : models.find((m) => m.id === choice.model);
    return picked ?? models.find((m) => m.default) ?? models[0];
}

// High, else Medium, else the model's first level.
function defaultEffort(model: Model | undefined): string | null {
    const levels = model?.efforts ?? [];
    return levels.find((l) => l === "high") ?? levels.find((l) => l === "medium") ?? levels[0] ?? null;
}

export function resolveEffort(model: Model | undefined, choice: ModelChoice): string | null {
    return choice.effort && model?.efforts.includes(choice.effort) ? choice.effort : defaultEffort(model);
}

// A choice made explicit and valid for the list: a model it has, a level that model takes, fast mode only where offered.
export function fitChoice(models: Model[], choice: ModelChoice): ModelChoice {
    const model = resolveModel(models, choice);
    if (!model) return choice;
    return {
        model: model.id,
        effort: resolveEffort(model, choice),
        fast: choice.fast && model.fast
    };
}

export function sameChoice(a: ModelChoice, b: ModelChoice): boolean {
    return a.model === b.model && a.effort === b.effort && a.fast === b.fast;
}

const EFFORT_LABELS: Record<string, string> = {
    xhigh: "Extra high"
};

export function effortLabel(effort: string): string {
    return EFFORT_LABELS[effort] ?? effort.charAt(0).toUpperCase() + effort.slice(1);
}
