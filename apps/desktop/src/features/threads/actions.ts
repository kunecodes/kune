import { closeThreadTabs } from "@/features/navigation/store";
import { removeThread, setArchived, setPinned, setTitle } from "@/features/threads/store";
import { toast } from "@/ui";

function report(message: string) {
    return (err: unknown) => {
        console.error(`threads: ${message}`, err);
        toast.error(message, { description: String(err) });
    };
}

export function togglePinned(threadId: string, pinned: boolean): void {
    setPinned(threadId, pinned).catch(report(pinned ? "Couldn't pin the thread" : "Couldn't unpin the thread"));
}

export function renameThread(threadId: string, title: string): void {
    setTitle(threadId, title).catch(report("Couldn't rename the thread"));
}

export function archiveThread(threadId: string): void {
    closeThreadTabs(threadId);
    setArchived(threadId, true).then(
        () => toast("Thread archived", { action: { label: "Undo", onClick: () => unarchiveThread(threadId) } }),
        report("Couldn't archive the thread")
    );
}

export function unarchiveThread(threadId: string): void {
    setArchived(threadId, false).catch(report("Couldn't unarchive the thread"));
}

export async function deleteThread(threadId: string): Promise<void> {
    try {
        await removeThread(threadId);
        closeThreadTabs(threadId);
    } catch (err) {
        report("Couldn't delete the thread")(err);
    }
}
