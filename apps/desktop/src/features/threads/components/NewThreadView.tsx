import { ProjectPicker } from "@/features/projects/components/ProjectPicker";
import { Composer } from "@/features/threads/components/Composer";

export function NewThreadView() {
    return (
        <div className="flex flex-1 flex-col items-center justify-center overflow-y-auto px-6 pb-[12vh]">
            <div className="flex w-full max-w-2xl flex-col gap-6">
                <div className="flex flex-col gap-1 text-center">
                    <h1 className="text-2xl font-medium text-text">
                        What are we building?
                    </h1>
                </div>
                <div className="flex flex-col gap-1.5">
                    <Composer />
                    <div className="flex min-w-0 px-1.5">
                        <ProjectPicker />
                    </div>
                </div>
            </div>
        </div>
    );
}
