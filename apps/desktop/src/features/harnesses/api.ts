import type { HarnessInfo, Model } from "@kunecodes/shared";
import { backend } from "@/lib/backend";

const EFFORTS = ["low", "medium", "high", "xhigh", "max"];

// `bun desktop dev:web` has no agents; mirrors what the claude CLI lists.
const DEV_MODELS: Model[] = (
    [
        ["opus", "Opus 5.5", "For complex work and everyday tasks", true, true],
        ["fable", "Fable 5.2", "For your toughest challenges", false, true],
        ["sonnet", "Sonnet 5.5", "Most efficient for simpler tasks", false, false],
        ["haiku", "Haiku 5.5", "Fastest for quick answers", false, false],
        ["claude-fable-5-1", "Fable 5.1", "Most capable for your hardest tasks", false, false],
        ["claude-opus-5", "Opus 5", "Best for everyday, complex tasks", false, true],
        ["claude-sonnet-5", "Sonnet 5", "Efficient for routine tasks", false, false],
        ["claude-haiku-4-5-20251001", "Haiku 4.5", "Fastest for quick answers", false, false]
    ] as const
).map(([id, name, description, isDefault, fast]) => ({
    id,
    name,
    description,
    efforts: id.startsWith("claude-haiku-4") ? [] : EFFORTS,
    default: isDefault,
    fast
}));

const DEV_HARNESSES: HarnessInfo[] = [
    {
        id: "claude",
        path: "/usr/local/bin/claude",
        version: "2.1.0",
        latest: "2.1.4",
        updateAvailable: true,
        updatable: true
    }
];

export const listModels = (harness: string, refresh = false) =>
    backend<Model[]>("harness_models", { harness, refresh }, () => DEV_MODELS);

export const listHarnesses = () => backend<HarnessInfo[]>("harness_list", undefined, () => DEV_HARNESSES);

export const updateHarness = (harness: string) =>
    backend<string>("harness_update", { harness }, () => "Already up to date");
