import { DEFAULT_SETTINGS, type Settings, type SettingsCategory } from "@kunecodes/shared";
import { create } from "zustand";
import { readSettings, writeSettings } from "@/features/settings/persist";

const SAVE_DELAY_MS = 250;

interface SettingsState {
    settings: Settings;
    loaded: boolean;
    modalOpen: boolean;
    setModalOpen: (open: boolean) => void;
    update: <C extends SettingsCategory, K extends keyof Settings[C]>(
        category: C,
        key: K,
        value: Settings[C][K],
    ) => void;
}

export const useSettings = create<SettingsState>()((set, get) => ({
    settings: DEFAULT_SETTINGS,
    loaded: false,
    modalOpen: false,
    setModalOpen: (modalOpen) => set({ modalOpen }),
    update: (category, key, value) => {
        const { settings } = get();
        set({ settings: { ...settings, [category]: { ...settings[category], [key]: value } } });
        scheduleSave();
    },
}));

let saveTimer: ReturnType<typeof setTimeout> | undefined;

function scheduleSave() {
    if (!useSettings.getState().loaded) return;
    clearTimeout(saveTimer);
    saveTimer = setTimeout(() => {
        writeSettings(useSettings.getState().settings).catch((err) => console.error("settings: save failed", err));
    }, SAVE_DELAY_MS);
}

let loading: Promise<void> | undefined;

export function loadSettings(): Promise<void> {
    loading ??= readSettings()
        .then(({ settings, dirty }) => {
            useSettings.setState({ settings, loaded: true });
            if (dirty) return writeSettings(settings);
        })
        .catch((err) => {
            console.error("settings: load failed", err);
            useSettings.setState({ loaded: true });
        });
    return loading;
}
