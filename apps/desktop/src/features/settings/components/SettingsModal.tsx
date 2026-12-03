import { SettingsPanel } from "@/features/settings/components/SettingsPanel";
import { useSettings } from "@/features/settings/store";
import { Modal } from "@/ui";

export function SettingsModal() {
    const open = useSettings((s) => s.modalOpen);
    const setOpen = useSettings((s) => s.setModalOpen);

    return (
        <Modal open={open} onOpenChange={setOpen}>
            <Modal.Content
                size="xl"
                className="h-[min(640px,100%)] flex-row gap-0 overflow-hidden p-0"
            >
                <SettingsPanel />
            </Modal.Content>
        </Modal>
    );
}
