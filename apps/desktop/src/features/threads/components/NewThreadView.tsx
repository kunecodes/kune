import { rememberChoice, useLastChoice } from "@/features/harnesses/models";
import { rememberPermissionMode, useLastPermissionMode } from "@/features/harnesses/permissions";
import { ProjectPicker } from "@/features/projects/components/ProjectPicker";
import { useSelectedProject } from "@/features/projects/store";
import { Composer } from "@/features/threads/components/Composer";
import { toastError } from "@/features/threads/errors";
import { startThread } from "@/features/threads/store";
import { toast } from "@/ui";

const HARNESS = "claude";

export function NewThreadView({ draftKey }: { draftKey: string }) {
    const project = useSelectedProject();
    const model = useLastChoice(HARNESS);
    const permissionMode = useLastPermissionMode();

    const start = (prompt: string, attachments: string[]) => {
        if (!project) {
            toast.error("Add a project first");
            return false;
        }
        startThread(project.path, HARNESS, model, permissionMode, prompt, attachments).catch(
            toastError("Couldn't start thread")
        );
    };

    return (
        <div className="flex flex-1 flex-col items-center justify-center overflow-y-auto px-6 pb-[12vh]">
            <div className="flex w-full max-w-2xl flex-col gap-6">
                <div className="flex flex-col gap-1 text-center">
                    <h1 className="text-2xl font-medium text-text">
                        What are we building?
                    </h1>
                </div>
                <div className="flex flex-col gap-1.5">
                    <Composer
                        draftKey={draftKey}
                        harness={HARNESS}
                        model={model}
                        onModelChange={(choice) => rememberChoice(HARNESS, choice)}
                        permissionMode={permissionMode}
                        onPermissionModeChange={rememberPermissionMode}
                        onSend={start}
                    />
                    <div className="flex min-w-0 px-1.5">
                        <ProjectPicker />
                    </div>
                </div>
            </div>
        </div>
    );
}
