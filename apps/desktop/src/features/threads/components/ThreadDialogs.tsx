import type { Thread } from "@kunecodes/shared";
import { useState } from "react";
import { deleteThread, renameThread } from "@/features/threads/actions";
import { threadTitle } from "@/features/threads/search";
import { Button, Input, Modal } from "@/ui";

export function RenameThreadDialog({ thread, close }: { thread: Thread; close: () => void }) {
    const [title, setTitle] = useState(threadTitle(thread));
    const valid = title.trim() !== "";

    return (
        <form
            className="flex flex-col gap-4"
            onSubmit={(event) => {
                event.preventDefault();
                if (!valid) return;
                renameThread(thread.id, title);
                close();
            }}
        >
            <Modal.Header>
                <Modal.Title>Rename thread</Modal.Title>
            </Modal.Header>
            <Input
                size="md"
                value={title}
                onValueChange={setTitle}
                onFocus={(event) => event.currentTarget.select()}
                aria-label="Thread title"
                spellCheck={false}
            />
            <Modal.Footer>
                <Modal.Close render={<Button variant="secondary" />}>Cancel</Modal.Close>
                <Button type="submit" disabled={!valid}>
                    Rename
                </Button>
            </Modal.Footer>
        </form>
    );
}

export function DeleteThreadDialog({ thread, close }: { thread: Thread; close: () => void }) {
    const [deleting, setDeleting] = useState(false);

    return (
        <>
            <Modal.Header>
                <Modal.Title>Delete thread?</Modal.Title>
                <Modal.Description>
                    “{threadTitle(thread)}” and its history will be deleted for good. This can’t be undone.
                </Modal.Description>
            </Modal.Header>
            <Modal.Footer>
                <Modal.Close render={<Button variant="secondary" />}>Cancel</Modal.Close>
                <Button
                    variant="destructive"
                    loading={deleting}
                    onClick={async () => {
                        setDeleting(true);
                        await deleteThread(thread.id);
                        close();
                    }}
                >
                    Delete
                </Button>
            </Modal.Footer>
        </>
    );
}
